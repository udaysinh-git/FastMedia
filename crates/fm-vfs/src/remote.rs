//! Servers as places. A protocol implements [`Remote`], and [`RemoteStorage`] makes a [`Storage`]
//! of it: retries, versions, the block cache and the disk cache are the same for all of them.

mod blocks;
mod originals;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock, Weak};
use std::thread;
use std::time::{Duration, Instant};

use bytes::Bytes;
use fm_core::{
    ByteSource, Cancel, Location, MediaKind, MemorySource, PlaceId, Retry, SourceKey, VPath,
    Version, VfsError, VfsErrorKind,
};

pub use blocks::BlockFile;
pub use originals::Originals;

use crate::storage::{Caps, Entry, ListOpts, ListPage, Name, Stat, Storage, join};

/// Files up to this size are fetched whole when they are opened, as local ones are.
const WHOLE: u64 = 64 << 20;
const PAGE: usize = 1_000;
/// Files whose version is remembered.
const KNOWN: usize = 200_000;
const RETRIES: [Duration; 3] = [
    Duration::from_millis(500),
    Duration::from_secs(1),
    Duration::from_secs(2),
];

/// One protocol. All calls block, run on listing and decode threads, and end soon after their
/// `cancel` fires. [`RemoteStorage`] repeats what is worth it.
pub trait Remote: Send + Sync {
    fn place(&self) -> PlaceId;

    fn caps(&self) -> Caps;

    fn tuning(&self) -> Tuning;

    /// All entries of a folder, with sizes and dates.
    fn list(&self, folder: &VPath, cancel: &Cancel) -> Result<Vec<Entry>, VfsError>;

    /// Follows links.
    fn stat(&self, path: &VPath, cancel: &Cancel) -> Result<Stat, VfsError>;

    /// Exactly the bytes from `offset` on. The caller knows the size and never asks for more than
    /// there is. `Changed` when the file is not the one of `known` any more.
    fn read(
        &self,
        path: &VPath,
        known: &Version,
        offset: u64,
        len: u32,
        cancel: &Cancel,
    ) -> Result<Bytes, VfsError>;

    /// See [`Storage::server_thumb`].
    fn thumbnail(
        &self,
        _path: &VPath,
        _kind: MediaKind,
        _edge: u32,
        _cancel: &Cancel,
    ) -> Result<Bytes, VfsError> {
        Err(VfsErrorKind::Unsupported.into())
    }

    /// See [`Storage::server_thumbs`].
    fn thumbnails(
        &self,
        _folder: &VPath,
        _names: &[Name],
        _edge: u32,
        _cancel: &Cancel,
        _each: &mut dyn FnMut(usize, Bytes),
    ) -> Result<(), VfsError> {
        Err(VfsErrorKind::Unsupported.into())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Tuning {
    /// Reading this many bytes too many is cheaper than another request.
    pub reopen_cost: u64,
    /// The largest request.
    pub max_range: u32,
}

/// A [`Storage`] over any [`Remote`].
pub struct RemoteStorage {
    remote: Arc<dyn Remote>,
    originals: Option<Arc<Originals>>,
    /// From the last listings, so that opening a file costs no request of its own.
    known: Mutex<HashMap<VPath, Version>>,
    /// All readers of one version share its blocks.
    open: Mutex<HashMap<SourceKey, Weak<BlockFile>>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl RemoteStorage {
    pub fn new(remote: Arc<dyn Remote>, originals: Option<Arc<Originals>>) -> Self {
        Self {
            remote,
            originals,
            known: Mutex::default(),
            open: Mutex::default(),
        }
    }

    /// Bytes that are there and all bytes, for a file that is being fetched whole.
    pub fn fetching(&self, path: &VPath) -> Option<(u64, u64)> {
        let open = lock(&self.open);
        let mut files = open.values().filter_map(Weak::upgrade);
        files.find_map(|file| file.progress(path))
    }

    fn version(&self, path: &VPath, cancel: &Cancel) -> Result<Version, VfsError> {
        if let Some(version) = lock(&self.known).get(path) {
            return Ok(version.clone());
        }
        let stat = retrying(cancel, || self.remote.stat(path, cancel))?;
        if stat.kind == MediaKind::Folder {
            return Err(self.error(path, VfsErrorKind::IsAFolder));
        }
        let version = version(&stat);
        lock(&self.known).insert(path.clone(), version.clone());
        Ok(version)
    }

    fn error(&self, path: &VPath, kind: VfsErrorKind) -> VfsError {
        VfsError {
            place: self.remote.place(),
            path: Some(path.clone()),
            ..kind.into()
        }
    }

    fn key(&self, path: &VPath, version: &Version) -> SourceKey {
        let place = self.remote.place();
        let location = Location {
            place,
            path: path.clone(),
            member: None,
        };
        SourceKey::new(&place.0.to_le_bytes(), &location, version)
    }

    fn blocks(&self, path: &VPath, version: &Version) -> Result<Arc<BlockFile>, VfsError> {
        let key = self.key(path, version);
        let mut open = lock(&self.open);
        if let Some(file) = open.get(&key).and_then(Weak::upgrade) {
            return Ok(file);
        }
        open.retain(|_, file| file.strong_count() > 0);
        let Some(len) = version.size else {
            return Err(self.error(path, VfsErrorKind::Protocol));
        };
        let file = BlockFile::new(Arc::clone(&self.remote), path.clone(), version.clone(), len);
        let file = Arc::new(file);
        open.insert(key, Arc::downgrade(&file));
        Ok(file)
    }

    /// Runs `read` with the version from the listing, and once more with the one that the server
    /// has now if the file has changed since.
    fn fresh<T>(
        &self,
        path: &VPath,
        cancel: &Cancel,
        read: impl Fn(Version) -> Result<T, VfsError>,
    ) -> Result<T, VfsError> {
        match read(self.version(path, cancel)?) {
            Err(error) if error.kind == VfsErrorKind::Changed => {
                lock(&self.known).remove(path);
                read(self.version(path, cancel)?)
            }
            result => result,
        }
    }

    fn whole(
        &self,
        path: &VPath,
        version: Version,
        max_bytes: u64,
        cancel: &Cancel,
    ) -> Result<Arc<dyn ByteSource>, VfsError> {
        let size = version.size.unwrap_or_default();
        if size > max_bytes {
            return Err(self.error(path, VfsErrorKind::TooLarge));
        }
        // Without a date nobody would notice that the kept file is an old one.
        let keep = self.remote.caps().stable_mtime && version.mtime_ns.is_some();
        let originals = self.originals.as_ref().filter(|_| keep);
        let key = self.key(path, &version);
        if let Some(bytes) =
            originals.and_then(|originals| originals.get(self.remote.place(), &key, size))
        {
            return Ok(Arc::new(MemorySource::new(bytes).with_version(version)));
        }
        let file = self.blocks(path, &version)?;
        if size > WHOLE {
            return Ok(file);
        }
        let bytes = file.read_all(cancel)?;
        if let Some(originals) = originals {
            originals.put(self.remote.place(), &key, &bytes);
        }
        Ok(Arc::new(MemorySource::new(bytes).with_version(version)))
    }
}

impl Storage for RemoteStorage {
    fn place(&self) -> PlaceId {
        self.remote.place()
    }

    fn caps(&self) -> Caps {
        self.remote.caps()
    }

    fn list(
        &self,
        folder: &VPath,
        _: ListOpts,
        cancel: &Cancel,
        page: &mut dyn FnMut(ListPage) -> Result<(), VfsError>,
    ) -> Result<(), VfsError> {
        let mut entries = retrying(cancel, || self.remote.list(folder, cancel))?;
        {
            let mut known = lock(&self.known);
            if known.len() + entries.len() > KNOWN {
                known.clear();
            }
            for entry in entries.iter().filter(|e| e.stat.kind != MediaKind::Folder) {
                if entry.stat.is_complete() {
                    known.insert(join(folder, &entry.name), version(&entry.stat));
                }
            }
        }
        while entries.len() > PAGE {
            let rest = entries.split_off(PAGE);
            page(ListPage { entries })?;
            entries = rest;
        }
        page(ListPage { entries })
    }

    fn stat(&self, path: &VPath, cancel: &Cancel) -> Result<Stat, VfsError> {
        retrying(cancel, || self.remote.stat(path, cancel))
    }

    fn open(
        &self,
        path: &VPath,
        max_bytes: u64,
        cancel: &Cancel,
    ) -> Result<Arc<dyn ByteSource>, VfsError> {
        self.fresh(path, cancel, |version| {
            self.whole(path, version, max_bytes, cancel)
        })
    }

    fn open_ranged(
        &self,
        path: &VPath,
        known: Option<&Version>,
        cancel: &Cancel,
    ) -> Result<Arc<dyn ByteSource>, VfsError> {
        let version = match known.filter(|version| version.size.is_some()) {
            Some(version) => version.clone(),
            None => self.version(path, cancel)?,
        };
        Ok(self.blocks(path, &version)?)
    }

    fn server_thumb(
        &self,
        path: &VPath,
        kind: MediaKind,
        edge: u32,
        cancel: &Cancel,
    ) -> Result<Bytes, VfsError> {
        let ask = || self.remote.thumbnail(path, kind, edge, cancel);
        match ask() {
            // The server had closed the connection.
            Err(error) if error.kind == VfsErrorKind::ConnectionLost => ask(),
            result => result,
        }
    }

    fn server_thumbs(
        &self,
        folder: &VPath,
        names: &[Name],
        edge: u32,
        cancel: &Cancel,
        each: &mut dyn FnMut(usize, Bytes),
    ) -> Result<(), VfsError> {
        self.remote.thumbnails(folder, names, edge, cancel, each)
    }
}

fn version(stat: &Stat) -> Version {
    Version {
        size: stat.size,
        mtime_ns: stat.mtime_ns,
        etag: None,
    }
}

/// Repeats a request that only reads, when that can help.
fn retrying<T>(
    cancel: &Cancel,
    mut request: impl FnMut() -> Result<T, VfsError>,
) -> Result<T, VfsError> {
    let mut waits = RETRIES.into_iter();
    loop {
        if cancel.is_cancelled() {
            return Err(VfsErrorKind::Cancelled.into());
        }
        let error = match request() {
            Err(error) => error,
            result => return result,
        };
        let again = error.kind.retry() == Retry::Soon || error.kind == VfsErrorKind::ConnectionLost;
        let Some(wait) = waits.next().filter(|_| again) else {
            return Err(error);
        };
        tracing::debug!(%error, "a request is repeated");
        let until = Instant::now() + wait;
        while Instant::now() < until && !cancel.is_cancelled() {
            thread::sleep(Duration::from_millis(20));
        }
    }
}

/// The remote places that are open. The local disks are not in here.
#[derive(Default)]
pub struct Places(RwLock<HashMap<PlaceId, Arc<dyn Storage>>>);

impl Places {
    /// Takes the place of an older one with the same id.
    pub fn add(&self, storage: Arc<dyn Storage>) {
        let mut places = self.0.write().unwrap_or_else(PoisonError::into_inner);
        places.insert(storage.place(), storage);
    }

    pub fn remove(&self, place: PlaceId) {
        let mut places = self.0.write().unwrap_or_else(PoisonError::into_inner);
        places.remove(&place);
    }

    /// `Offline` when nobody has opened the place in this session.
    pub fn get(&self, place: PlaceId) -> Result<Arc<dyn Storage>, VfsError> {
        let places = self.0.read().unwrap_or_else(PoisonError::into_inner);
        places.get(&place).cloned().ok_or_else(|| VfsError {
            place,
            ..VfsErrorKind::Offline.into()
        })
    }
}
