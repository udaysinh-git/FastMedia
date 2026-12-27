use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use bytes::Bytes;

use crate::{Cancel, Version, VfsError, VfsErrorKind};

/// Bytes of one version of a file, wherever it is stored.
#[allow(clippy::len_without_is_empty)] // the length may be unknown
pub trait ByteSource: Send + Sync {
    fn len(&self) -> Option<u64>;
    fn version(&self) -> &Version;
    /// May return fewer bytes than asked for. Zero means the end of the file.
    fn read_at(&self, offset: u64, buf: &mut [u8], cancel: &Cancel) -> Result<usize, VfsError>;
    /// Set when the file is already in memory.
    fn whole(&self) -> Option<Bytes> {
        None
    }
    fn local_path(&self) -> Option<&Path> {
        None
    }
}

/// A file that has been read into memory.
#[derive(Clone, Debug, Default)]
pub struct MemorySource {
    bytes: Bytes,
    version: Version,
    path: Option<PathBuf>,
}

impl MemorySource {
    pub fn new(bytes: impl Into<Bytes>) -> Self {
        let bytes = bytes.into();
        let version = Version {
            size: Some(bytes.len() as u64),
            ..Version::default()
        };
        Self {
            bytes,
            version,
            path: None,
        }
    }

    pub fn with_version(mut self, version: Version) -> Self {
        self.version = version;
        self
    }

    pub fn with_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.path = Some(path.into());
        self
    }
}

impl ByteSource for MemorySource {
    fn len(&self) -> Option<u64> {
        Some(self.bytes.len() as u64)
    }

    fn version(&self) -> &Version {
        &self.version
    }

    fn read_at(&self, offset: u64, buf: &mut [u8], cancel: &Cancel) -> Result<usize, VfsError> {
        if cancel.is_cancelled() {
            return Err(VfsErrorKind::Cancelled.into());
        }
        let start = usize::try_from(offset).unwrap_or(usize::MAX);
        let rest = self.bytes.get(start..).unwrap_or_default();
        let count = rest.len().min(buf.len());
        buf[..count].copy_from_slice(&rest[..count]);
        Ok(count)
    }

    fn whole(&self) -> Option<Bytes> {
        Some(self.bytes.clone())
    }

    fn local_path(&self) -> Option<&Path> {
        self.path.as_deref()
    }
}

/// `Read + Seek` over a `ByteSource`. Every read checks the cancel token, which stops decoders
/// that have no cancel hook of their own.
pub struct Seekable<'a> {
    source: &'a dyn ByteSource,
    cancel: &'a Cancel,
    position: u64,
}

impl<'a> Seekable<'a> {
    pub fn new(source: &'a dyn ByteSource, cancel: &'a Cancel) -> Self {
        Self {
            source,
            cancel,
            position: 0,
        }
    }
}

impl Read for Seekable<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.cancel.is_cancelled() {
            return Err(io::Error::other(VfsError::from(VfsErrorKind::Cancelled)));
        }
        let count = self
            .source
            .read_at(self.position, buf, self.cancel)
            .map_err(io::Error::other)?;
        self.position += count as u64;
        Ok(count)
    }
}

impl Seek for Seekable<'_> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let position = match to {
            SeekFrom::Start(offset) => Some(offset),
            SeekFrom::Current(offset) => self.position.checked_add_signed(offset),
            SeekFrom::End(offset) => self
                .source
                .len()
                .ok_or(io::ErrorKind::Unsupported)?
                .checked_add_signed(offset),
        };
        self.position = position.ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.position)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_past_the_end_are_empty() {
        let source = MemorySource::new(&b"abc"[..]);
        let mut buf = [0; 4];
        let cancel = Cancel::new();
        assert_eq!(source.read_at(1, &mut buf, &cancel).unwrap(), 2);
        assert_eq!(&buf[..2], b"bc");
        assert_eq!(source.read_at(3, &mut buf, &cancel).unwrap(), 0);
        assert_eq!(source.read_at(u64::MAX, &mut buf, &cancel).unwrap(), 0);
    }

    #[test]
    fn seekable_moves_and_stops() {
        let source = MemorySource::new(&b"0123456789"[..]);
        let cancel = Cancel::new();
        let mut file = Seekable::new(&source, &cancel);
        file.seek(SeekFrom::End(-3)).unwrap();
        let mut rest = String::new();
        file.read_to_string(&mut rest).unwrap();
        assert_eq!(rest, "789");
        assert!(file.seek(SeekFrom::Current(-11)).is_err());

        file.rewind().unwrap();
        cancel.cancel();
        let error = file.read(&mut [0; 4]).unwrap_err();
        assert_eq!(VfsError::from(error).kind, VfsErrorKind::Cancelled);
    }
}
