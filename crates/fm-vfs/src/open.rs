use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use fm_core::trace::{self, Stage};
use fm_core::{
    AllocError, ByteSource, Cancel, Location, MemorySource, PlaceId, Version, VfsError,
    VfsErrorKind,
};

use crate::local::{LocalStorage, failed, is_in_local_archive, modified};
use crate::storage::{Storage, is_plain};

/// Larger files are read piece by piece.
const WHOLE: u64 = 64 << 20;
/// Between two looks at the cancel token.
const STEP: usize = 1 << 20;

/// Opens a local file for a decoder. Files of up to 64 MB are read whole on the calling thread,
/// so that `ByteSource::whole` works. Larger ones are read piece by piece and never memory mapped,
/// since a file that shrinks while it is mapped would end the process.
///
/// `max_bytes` is `Limits::max_input_bytes`. The version comes from the opened file.
pub fn open_local(
    location: &Location,
    max_bytes: u64,
    cancel: &Cancel,
) -> Result<Arc<dyn ByteSource>, VfsError> {
    if !is_plain(location, PlaceId::LOCAL) {
        return Err(VfsErrorKind::Unsupported.into());
    }
    LocalStorage.open(&location.path, max_bytes, cancel)
}

/// The first `most` bytes of a local file, for the facts at its start. The version is that of the
/// whole file.
pub fn open_head(
    location: &Location,
    most: usize,
    cancel: &Cancel,
) -> Result<Arc<dyn ByteSource>, VfsError> {
    let path = location.path.as_local();
    let Some(path) = path.filter(|_| is_plain(location, PlaceId::LOCAL)) else {
        return Err(VfsErrorKind::Unsupported.into());
    };
    if cancel.is_cancelled() {
        return Err(VfsErrorKind::Cancelled.into());
    }
    if is_in_local_archive(&location.path, false) {
        return LocalStorage.open(&location.path, u64::MAX, cancel);
    }
    let (mut file, about) = open_file(path)?;
    let len = about.len().min(most as u64) as usize;
    let version = version(&about);
    let bytes = read_whole(&mut file, len, cancel)?;
    let source = MemorySource::new(bytes).with_version(version);
    Ok(Arc::new(source))
}

/// A local file that is read piece by piece whatever its size, for a library that needs little of it.
pub fn open_pieces(path: &Path) -> Result<Arc<dyn ByteSource>, VfsError> {
    let (file, about) = open_file(path)?;
    Ok(Arc::new(LocalFile {
        file,
        len: about.len(),
        version: version(&about),
        path: path.to_owned(),
    }))
}

fn version(about: &fs::Metadata) -> Version {
    Version {
        size: Some(about.len()),
        mtime_ns: modified(about),
        etag: None,
    }
}

/// Only a regular file, with what the system says about it.
fn open_file(path: &Path) -> Result<(File, fs::Metadata), VfsError> {
    let with_path = |error| failed(path, error);
    let _opening = trace::span(Stage::Open);
    // Asked before the file is opened: opening a pipe waits for its other end.
    let about = fs::metadata(path).map_err(with_path)?;
    if about.is_dir() {
        return Err(with_path(io::ErrorKind::IsADirectory.into()));
    }
    if !about.is_file() {
        return Err(with_path(io::Error::new(
            io::ErrorKind::Unsupported,
            "not a regular file",
        )));
    }
    let file = File::open(path).map_err(with_path)?;
    // The path can lead to another file by now.
    let about = file.metadata().map_err(with_path)?;
    Ok((file, about))
}

pub(crate) fn open_path(
    path: &Path,
    max_bytes: u64,
    cancel: &Cancel,
) -> Result<Arc<dyn ByteSource>, VfsError> {
    if cancel.is_cancelled() {
        return Err(VfsErrorKind::Cancelled.into());
    }
    let with_path = |error| failed(path, error);
    let (mut file, about) = open_file(path)?;
    let len = about.len();
    if len > max_bytes {
        return Err(with_path(io::ErrorKind::FileTooLarge.into()));
    }
    let version = version(&about);
    if len > WHOLE {
        return Ok(Arc::new(LocalFile {
            file,
            len,
            version,
            path: path.to_owned(),
            is_named: true,
        }));
    }
    let bytes = read_whole(&mut file, len as usize, cancel).map_err(|error| {
        // Keeps `Cancelled` apart from the errors of the system.
        VfsError {
            path: Some(fm_core::VPath::local(path)),
            ..error
        }
    })?;
    let source = MemorySource::new(bytes).with_version(version);
    Ok(Arc::new(source.with_path(path)))
}

/// At most `len` bytes, since the file can grow while it is read.
fn read_whole(file: &mut File, len: usize, cancel: &Cancel) -> Result<Vec<u8>, VfsError> {
    let mut reading = trace::span(Stage::Read);
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(len)
        .map_err(|_| io::Error::other(AllocError { bytes: len as u64 }))?;
    while bytes.len() < len {
        if cancel.is_cancelled() {
            return Err(VfsErrorKind::Cancelled.into());
        }
        let step = STEP.min(len - bytes.len()) as u64;
        if file.by_ref().take(step).read_to_end(&mut bytes)? == 0 {
            break;
        }
    }
    reading.add_bytes(bytes.len() as u64);
    Ok(bytes)
}

/// A file too large for memory. Reads name their offset, so threads can share it.
pub(crate) struct LocalFile {
    file: File,
    len: u64,
    version: Version,
    path: PathBuf,
    /// The path is the one that the user knows.
    is_named: bool,
}

/// A file of a server that is on this computer. Nobody learns its path, whose name says nothing.
pub(crate) fn open_kept(path: &Path, version: Version) -> Result<LocalFile, VfsError> {
    let (file, about) = open_file(path)?;
    Ok(LocalFile {
        file,
        len: about.len(),
        version,
        path: path.to_owned(),
        is_named: false,
    })
}

impl ByteSource for LocalFile {
    fn len(&self) -> Option<u64> {
        Some(self.len)
    }

    fn version(&self) -> &Version {
        &self.version
    }

    fn read_at(&self, offset: u64, buf: &mut [u8], cancel: &Cancel) -> Result<usize, VfsError> {
        let len = buf.len().min(STEP);
        let mut reading = trace::span(Stage::Read);
        loop {
            if cancel.is_cancelled() {
                return Err(VfsErrorKind::Cancelled.into());
            }
            match read_at(&self.file, &mut buf[..len], offset) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                result => {
                    reading.add_bytes(result.as_ref().map_or(0, |read| *read as u64));
                    return result.map_err(|error| failed(&self.path, error));
                }
            }
        }
    }

    fn local_path(&self) -> Option<&Path> {
        self.is_named.then_some(&*self.path)
    }
}

#[cfg(windows)]
fn read_at(file: &File, buf: &mut [u8], offset: u64) -> io::Result<usize> {
    std::os::windows::fs::FileExt::seek_read(file, buf, offset)
}

#[cfg(unix)]
fn read_at(file: &File, buf: &mut [u8], offset: u64) -> io::Result<usize> {
    std::os::unix::fs::FileExt::read_at(file, buf, offset)
}
