//! Thumbnails on disk.
//!
//! The plan keeps them as blobs in SQLite. Until `fm-db` exists there is one file for each, behind
//! [`ThumbStore`], so that the database can take its place without a change elsewhere.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use fm_core::{Size, SourceKey, ThumbBucket};

/// Start of every file. The last byte is the version of the program part that makes thumbnails.
const MAGIC: [u8; 4] = *b"FMT\x01";
const HEAD: usize = 12;
/// No thumbnail comes near this.
const LARGEST: u64 = 8 << 20;
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// Long edge of a stored thumbnail.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum Tier {
    Px320,
    Px640,
}

impl Tier {
    /// The smallest tier from which a texture of this size can be made.
    pub const fn of(bucket: ThumbBucket) -> Self {
        match bucket {
            ThumbBucket::Px128 | ThumbBucket::Px256 => Self::Px320,
            ThumbBucket::Px512 | ThumbBucket::Px640 => Self::Px640,
        }
    }

    pub const fn edge(self) -> u32 {
        match self {
            Self::Px320 => 320,
            Self::Px640 => 640,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StoredThumb {
    /// Displayed size of the picture itself.
    pub full_size: Size,
    /// A small picture file. The store does not look into it.
    pub data: Vec<u8>,
}

/// Keeps thumbnails between two runs. Called from decode threads. Everything here may fail and
/// then costs only the time to make the thumbnail again, so no call reports an error.
pub trait ThumbStore: Send + Sync {
    /// The key holds path, size and date of the file, so a changed file is not found.
    fn get(&self, key: &SourceKey, tier: Tier) -> Option<StoredThumb>;
    fn put(&self, key: &SourceKey, tier: Tier, thumb: &StoredThumb);
}

/// One file for each thumbnail. The date of a file is the day of its last use.
pub struct FileThumbs {
    folder: PathBuf,
    limit: u64,
    /// Bytes of all files. `None` before the first look at the folder.
    used: Mutex<Option<u64>>,
    /// For the names of unfinished files.
    writes: AtomicU64,
}

impl FileThumbs {
    pub const USUAL_LIMIT: u64 = 1 << 30;

    /// `folder` belongs to the store alone and is made with the first thumbnail. When the files
    /// pass `limit` bytes, those that were not used for the longest time go.
    pub fn new(folder: impl Into<PathBuf>, limit: u64) -> Self {
        Self {
            folder: folder.into(),
            limit,
            used: Mutex::new(None),
            writes: AtomicU64::new(0),
        }
    }

    fn path(&self, key: &SourceKey, tier: Tier) -> PathBuf {
        let name: String = key.0.iter().map(|byte| format!("{byte:02x}")).collect();
        self.folder
            .join(&name[..2])
            .join(format!("{name}-{}", tier.edge()))
    }

    fn read(path: &Path) -> io::Result<Option<StoredThumb>> {
        let mut file = File::open(path)?;
        let about = file.metadata()?;
        if about.len() > LARGEST {
            return Ok(None);
        }
        let mut data = Vec::with_capacity(about.len() as usize);
        file.read_to_end(&mut data)?;
        drop(file);
        let unused = about.modified().ok().and_then(|at| at.elapsed().ok());
        if unused.is_some_and(|time| time > DAY) {
            // The thumbnail is good without it.
            let file = OpenOptions::new().write(true).open(path);
            let _ = file.and_then(|file| file.set_modified(SystemTime::now()));
        }
        let Some((head, _)) = data.split_first_chunk::<HEAD>() else {
            return Ok(None);
        };
        let [m0, m1, m2, m3, w0, w1, w2, w3, h0, h1, h2, h3] = *head;
        if [m0, m1, m2, m3] != MAGIC {
            return Ok(None);
        }
        let full_size = Size::new(
            u32::from_le_bytes([w0, w1, w2, w3]),
            u32::from_le_bytes([h0, h1, h2, h3]),
        );
        data.drain(..HEAD);
        Ok(Some(StoredThumb { full_size, data }))
    }

    fn write(&self, path: &Path, thumb: &StoredThumb) -> io::Result<()> {
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)?;
        }
        // Complete or not there at all, also with two programs at work.
        let number = self.writes.fetch_add(1, Ordering::Relaxed);
        let part = path.with_extension(format!("{}-{number}.part", std::process::id()));
        let written = File::create(&part).and_then(|mut file| {
            file.write_all(&MAGIC)?;
            file.write_all(&thumb.full_size.width.to_le_bytes())?;
            file.write_all(&thumb.full_size.height.to_le_bytes())?;
            file.write_all(&thumb.data)
        });
        let result = written.and_then(|()| fs::rename(&part, path));
        if result.is_err() {
            let _ = fs::remove_file(&part);
        }
        result
    }

    fn files(&self) -> Vec<(SystemTime, u64, PathBuf)> {
        let mut found = Vec::new();
        let folders = fs::read_dir(&self.folder).into_iter().flatten().flatten();
        for folder in folders {
            for file in fs::read_dir(folder.path()).into_iter().flatten().flatten() {
                if let Ok(about) = file.metadata()
                    && about.is_file()
                {
                    let used = about.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                    found.push((used, about.len(), file.path()));
                }
            }
        }
        found
    }

    /// Counts a new file and makes room when there is too much.
    fn account(&self, bytes: u64) {
        let mut used = self.used.lock().unwrap_or_else(PoisonError::into_inner);
        let total = match *used {
            Some(total) => total + bytes,
            // The new file is already there.
            None => self.files().iter().map(|(_, bytes, _)| bytes).sum(),
        };
        *used = Some(total);
        if total <= self.limit {
            return;
        }
        // The disk knows better than the count, which another program may have changed.
        let mut files = self.files();
        files.sort_unstable();
        let mut total: u64 = files.iter().map(|(_, bytes, _)| bytes).sum();
        for (_, bytes, path) in files {
            if total <= self.limit / 10 * 9 {
                break;
            }
            if fs::remove_file(path).is_ok() {
                total -= bytes;
            }
        }
        *used = Some(total);
    }
}

impl ThumbStore for FileThumbs {
    fn get(&self, key: &SourceKey, tier: Tier) -> Option<StoredThumb> {
        Self::read(&self.path(key, tier)).ok()?
    }

    fn put(&self, key: &SourceKey, tier: Tier, thumb: &StoredThumb) {
        match self.write(&self.path(key, tier), thumb) {
            Ok(()) => self.account((HEAD + thumb.data.len()) as u64),
            Err(error) => tracing::debug!(%error, "cannot store a thumbnail"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumbnails_come_back_and_the_oldest_go_first() {
        let folder = tempfile::tempdir().unwrap();
        let store = FileThumbs::new(folder.path().join("thumbs"), 1000);
        let key = |n: u8| SourceKey([n; 16]);
        let thumb = StoredThumb {
            full_size: Size::new(6000, 4000),
            data: vec![7; 288],
        };
        assert_eq!(store.get(&key(1), Tier::Px320), None);
        for n in 1..=3 {
            store.put(&key(n), Tier::Px320, &thumb);
            // The dates of files written in a row can be equal.
            let file = OpenOptions::new()
                .write(true)
                .open(store.path(&key(n), Tier::Px320));
            let day = SystemTime::now() - DAY * (10 - u32::from(n));
            file.unwrap().set_modified(day).unwrap();
        }
        // A look at the first one makes it the newest.
        assert_eq!(store.get(&key(1), Tier::Px320), Some(thumb.clone()));
        assert_eq!(store.get(&key(1), Tier::Px640), None);
        store.put(&key(4), Tier::Px320, &thumb);
        let left: Vec<u8> = (1..=4)
            .filter(|n| store.get(&key(*n), Tier::Px320).is_some())
            .collect();
        assert_eq!(left, [1, 3, 4]);
    }
}
