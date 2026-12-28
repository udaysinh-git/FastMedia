use fm_core::tune;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use bytes::Bytes;
use fm_core::{PlaceId, SourceKey};

use super::lock;

/// Files from servers on the local disk, 01 section 6.2. The date of a file says when it was used
/// last. The folder belongs to this cache alone.
///
/// A disk that is full or broken costs only the cache, so errors end up in the log.
pub struct Originals {
    folder: PathBuf,
    /// `None` for that of the settings.
    limit: Option<u64>,
    /// Bytes in the folder. `None` until the first file is added.
    total: Mutex<Option<u64>>,
    parts: AtomicU64,
}

impl Originals {
    /// Touches the disk only with the first file.
    pub fn new(folder: impl Into<PathBuf>, limit: u64) -> Self {
        Self {
            folder: folder.into(),
            limit: Some(limit),
            total: Mutex::default(),
            parts: AtomicU64::new(0),
        }
    }

    /// With the limit of the settings, also after it has changed. 0 keeps nothing new.
    pub fn following_settings(folder: impl Into<PathBuf>) -> Self {
        Self {
            limit: None,
            ..Self::new(folder, 0)
        }
    }

    fn limit(&self) -> u64 {
        self.limit.unwrap_or_else(|| tune::ORIGINALS_MB.bytes())
    }

    /// The files of one place, in a folder of their own.
    fn of(&self, place: PlaceId) -> PathBuf {
        self.folder.join(format!("{:08x}", place.0))
    }

    pub(super) fn path(&self, place: PlaceId, key: &SourceKey) -> PathBuf {
        let name: String = key.0.iter().map(|byte| format!("{byte:02x}")).collect();
        self.of(place).join(name)
    }

    /// Bytes that are kept of one place. Reads the disk.
    pub fn size_of(&self, place: PlaceId) -> u64 {
        let files = fs::read_dir(self.of(place)).into_iter().flatten().flatten();
        let sizes = files.filter_map(|file| Some(file.metadata().ok()?.len()));
        sizes.sum()
    }

    /// Removes what is kept of one place.
    pub fn forget(&self, place: PlaceId) -> io::Result<()> {
        let mut total = lock(&self.total);
        // The next file counts the rest.
        *total = None;
        match fs::remove_dir_all(self.of(place)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }

    /// `None` as well for a file of another size, which was cut off by a crash.
    /// Without a size any file will do.
    pub(super) fn get(&self, place: PlaceId, key: &SourceKey, size: Option<u64>) -> Option<Bytes> {
        let path = self.path(place, key);
        let bytes = fs::read(&path).ok()?;
        if size.is_some_and(|size| bytes.len() as u64 != size) {
            return None;
        }
        let touched = File::options()
            .write(true)
            .open(&path)
            .and_then(|file| file.set_modified(SystemTime::now()));
        if let Err(error) = touched {
            tracing::debug!(%error, "cannot mark a kept file as used");
        }
        Some(bytes.into())
    }

    /// One file takes at most an eighth of the room.
    pub(super) fn put(&self, place: PlaceId, key: &SourceKey, bytes: &[u8]) {
        if bytes.len() as u64 > self.limit() / 8 {
            return;
        }
        if let Err(error) = self.write(&self.path(place, key), bytes) {
            tracing::debug!(%error, "cannot keep a file from a server");
            return;
        }
        let mut total = lock(&self.total);
        let sum = match *total {
            Some(sum) => sum + bytes.len() as u64,
            None => self.files().iter().map(|file| file.1).sum(),
        };
        *total = Some(if sum > self.limit() {
            self.shrink()
        } else {
            sum
        });
    }

    fn write(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        private_folder(path.parent().unwrap_or(&self.folder))?;
        let part = self.parts.fetch_add(1, Ordering::Relaxed);
        let part = path.with_extension(format!("{}-{part}.part", std::process::id()));
        let written = File::create(&part)
            .and_then(|mut file| file.write_all(bytes))
            .and_then(|()| fs::rename(&part, path));
        if written.is_err() {
            // The first error says more.
            let _ = fs::remove_file(&part);
        }
        written
    }

    /// Path, size and last use of everything in the folder.
    pub(super) fn files(&self) -> Vec<(PathBuf, u64, SystemTime)> {
        let entries = |folder: &Path| fs::read_dir(folder).into_iter().flatten().flatten();
        entries(&self.folder)
            .flat_map(|sub| entries(&sub.path()).collect::<Vec<_>>())
            .filter_map(|file| {
                let about = file.metadata().ok()?;
                Some((file.path(), about.len(), about.modified().ok()?))
            })
            .collect()
    }

    /// Removes what was not used for the longest time, down to nine tenths of the limit. Returns
    /// the rest.
    fn shrink(&self) -> u64 {
        let mut files = self.files();
        files.sort_by_key(|file| file.2);
        let mut sum = files.iter().map(|file| file.1).sum();
        for (path, size, _) in files {
            if sum <= self.limit() / 10 * 9 && path.extension() != Some(OsStr::new("part")) {
                continue;
            }
            // Another thread may still write a part. It then keeps the file only in memory.
            if fs::remove_file(path).is_ok() {
                sum -= size;
            }
        }
        sum
    }
}

fn private_folder(folder: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(folder)
}
