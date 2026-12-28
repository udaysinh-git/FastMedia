//! Servers as places. A protocol implements [`Remote`], and [`RemoteStorage`] makes a [`Storage`]
//! of it: retries, versions, the block cache and the disk cache are the same for all of them.

mod blocks;
mod listings;
mod offline;
mod originals;
#[cfg(test)]
mod tests;
mod write;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock, Weak};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use bytes::Bytes;
use fm_core::{
    ByteSource, Cancel, Location, MediaKind, MemorySource, PlaceId, Retry, SourceKey, VPath,
    Version, VfsError, VfsErrorKind,
};

pub use blocks::BlockFile;
pub use listings::Listings;
pub use offline::Offline;
pub use originals::Originals;
pub use write::{NewShare, RemoteWrite, Share, Upload};

use crate::archive::{self, Archive, Shelf};
use crate::open::{LocalFile, open_kept};
use crate::storage::{Caps, Entry, ListOpts, ListPage, Name, Stat, Storage, join};

/// Files up to this size are fetched whole when they are opened, as local ones are.
const WHOLE: u64 = 64 << 20;
const PAGE: usize = 1_000;
/// Files whose version is remembered.
const KNOWN: usize = 200_000;
/// Folders whose time is remembered.
const CHECKED: usize = 10_000;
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

    /// What an index of the server knows below a folder: paths that may hold all of the words, and
    /// whether each is a folder. `None` without such an index.
    fn search(
        &self,
        folder: &VPath,
        words: &[String],
        cancel: &Cancel,
    ) -> Result<Option<Vec<(VPath, bool)>>, VfsError> {
        let _ = (folder, words, cancel);
        Ok(None)
    }

    /// `None` when nothing can be changed over this protocol.
    fn writer(&self) -> Option<&dyn RemoteWrite> {
        None
    }
}

/// Notes after each request whether the server can be reached.
struct Noted {
    remote: Arc<dyn Remote>,
    is_offline: AtomicBool,
}

impl Noted {
    fn note<T>(&self, result: Result<T, VfsError>) -> Result<T, VfsError> {
        match &result {
            Err(error) if error.kind == VfsErrorKind::Offline => {
                self.is_offline.store(true, Ordering::Relaxed);
            }
            // These say nothing about the server.
            Err(error)
                if matches!(
                    error.kind,
                    VfsErrorKind::Cancelled | VfsErrorKind::TimedOut | VfsErrorKind::ConnectionLost
                ) => {}
            _ => self.is_offline.store(false, Ordering::Relaxed),
        }
        result
    }
}

impl Remote for Noted {
    fn place(&self) -> PlaceId {
        self.remote.place()
    }

    fn caps(&self) -> Caps {
        self.remote.caps()
    }

    fn tuning(&self) -> Tuning {
        self.remote.tuning()
    }

    fn list(&self, folder: &VPath, cancel: &Cancel) -> Result<Vec<Entry>, VfsError> {
        self.note(self.remote.list(folder, cancel))
    }

    fn stat(&self, path: &VPath, cancel: &Cancel) -> Result<Stat, VfsError> {
        self.note(self.remote.stat(path, cancel))
    }

    fn read(
        &self,
        path: &VPath,
        known: &Version,
        offset: u64,
        len: u32,
        cancel: &Cancel,
    ) -> Result<Bytes, VfsError> {
        self.note(self.remote.read(path, known, offset, len, cancel))
    }

    // Many servers make none, and then these ask nobody.
    fn thumbnail(
        &self,
        path: &VPath,
        kind: MediaKind,
        edge: u32,
        cancel: &Cancel,
    ) -> Result<Bytes, VfsError> {
        match self.remote.thumbnail(path, kind, edge, cancel) {
            Err(error) if error.kind == VfsErrorKind::Unsupported => Err(error),
            result => self.note(result),
        }
    }

    fn thumbnails(
        &self,
        folder: &VPath,
        names: &[Name],
        edge: u32,
        cancel: &Cancel,
        each: &mut dyn FnMut(usize, Bytes),
    ) -> Result<(), VfsError> {
        match self.remote.thumbnails(folder, names, edge, cancel, each) {
            Err(error) if error.kind == VfsErrorKind::Unsupported => Err(error),
            result => self.note(result),
        }
    }

    fn search(
        &self,
        folder: &VPath,
        words: &[String],
        cancel: &Cancel,
    ) -> Result<Option<Vec<(VPath, bool)>>, VfsError> {
        match self.remote.search(folder, words, cancel) {
            Ok(None) => Ok(None),
            result => self.note(result),
        }
    }

    fn writer(&self) -> Option<&dyn RemoteWrite> {
        self.remote.writer()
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
    remote: Arc<Noted>,
    originals: Option<Arc<Originals>>,
    listings: Option<Arc<Listings>>,
    offline: Option<Arc<Offline>>,
    /// The user wants nothing changed in this place.
    read_only: AtomicBool,
    archives: Shelf,
    /// When the server has told last what is in a folder.
    checked: Mutex<HashMap<VPath, SystemTime>>,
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
            remote: Arc::new(Noted {
                remote,
                is_offline: AtomicBool::new(false),
            }),
            originals,
            listings: None,
            offline: None,
            read_only: AtomicBool::new(false),
            archives: Shelf::default(),
            checked: Mutex::default(),
            known: Mutex::default(),
            open: Mutex::default(),
        }
    }

    /// Keeps what the folders hold.
    #[must_use]
    pub fn with_listings(self, listings: Option<Arc<Listings>>) -> Self {
        Self { listings, ..self }
    }

    /// Has the folders that stay on this computer. Reads the disk.
    #[must_use]
    pub fn with_offline(self, offline: Option<Arc<Offline>>) -> Self {
        let place = self.remote.place();
        if let Some(offline) = &offline {
            offline.look(place);
        }
        if let Some(originals) = &self.originals {
            originals.look(place);
        }
        Self { offline, ..self }
    }

    /// Refuses every change before anything is sent.
    #[must_use]
    pub fn with_read_only(self, read_only: bool) -> Self {
        self.read_only.store(read_only, Ordering::Relaxed);
        self
    }

    pub fn is_read_only(&self) -> bool {
        self.read_only.load(Ordering::Relaxed)
    }

    /// From now on, also for a transfer that has begun with it.
    pub fn refuse_changes(&self) {
        self.read_only.store(true, Ordering::Relaxed);
    }

    /// One change on the server. It is not repeated, since nobody knows whether it was done.
    fn change<T>(
        &self,
        path: &VPath,
        work: impl FnOnce(&dyn RemoteWrite) -> Result<T, VfsError>,
    ) -> Result<T, VfsError> {
        if self.is_read_only() {
            return Err(self.error(path, VfsErrorKind::ReadOnly));
        }
        if self.archive(path, false, &Cancel::new())?.is_some() {
            return Err(self.error(path, VfsErrorKind::ReadOnly));
        }
        let writer = self.remote.writer();
        let writer = writer.ok_or_else(|| self.error(path, VfsErrorKind::Unsupported))?;
        lock(&self.known).remove(path);
        self.remote.note(work(writer))
    }

    pub fn make_folder(&self, path: &VPath, cancel: &Cancel) -> Result<(), VfsError> {
        self.change(path, |writer| writer.make_folder(path, cancel))
    }

    pub fn rename(&self, from: &VPath, to: &VPath, cancel: &Cancel) -> Result<(), VfsError> {
        if self.is_in_archive(to, false) {
            return Err(self.error(to, VfsErrorKind::ReadOnly));
        }
        self.change(from, |writer| writer.rename(from, to, cancel))
    }

    pub fn remove(&self, path: &VPath, is_folder: bool, cancel: &Cancel) -> Result<(), VfsError> {
        self.change(path, |writer| writer.remove(path, is_folder, cancel))
    }

    pub fn copy(&self, from: &VPath, to: &VPath, cancel: &Cancel) -> Result<(), VfsError> {
        if self.is_in_archive(from, false) {
            return Err(self.error(from, VfsErrorKind::Unsupported));
        }
        self.change(to, |writer| writer.copy(from, to, cancel))
    }

    /// See [`RemoteWrite::upload`].
    pub fn upload(
        &self,
        upload: &Upload<'_>,
        cancel: &Cancel,
        sent: &mut dyn FnMut(u64),
    ) -> Result<VPath, VfsError> {
        self.change(upload.to, |writer| writer.upload(upload, cancel, sent))
    }

    /// See [`RemoteWrite::share`].
    pub fn share(&self, new: &NewShare<'_>, cancel: &Cancel) -> Result<Share, VfsError> {
        self.change(&VPath::remote("/"), |writer| writer.share(new, cancel))
    }

    /// See [`RemoteWrite::shares`].
    pub fn shares(&self, cancel: &Cancel) -> Result<Vec<Share>, VfsError> {
        self.change(&VPath::remote("/"), |writer| writer.shares(cancel))
    }

    /// See [`RemoteWrite::unshare`].
    pub fn unshare(&self, key: &str, cancel: &Cancel) -> Result<(), VfsError> {
        self.change(&VPath::remote("/"), |writer| writer.unshare(key, cancel))
    }

    /// See [`RemoteWrite::abandon`].
    pub fn abandon(&self, upload: &Upload<'_>) {
        if let Some(writer) = self.remote.writer().filter(|_| !self.is_read_only()) {
            writer.abandon(upload);
        }
    }

    /// Begins to keep a folder on this computer. Refused when nothing of this place may stay here,
    /// and when a folder above it is kept already.
    pub fn keep_folder(&self, folder: &VPath) -> Result<(), VfsError> {
        let offline = self.offline.as_ref();
        let offline = offline.ok_or_else(|| self.error(folder, VfsErrorKind::Unsupported))?;
        let place = self.remote.place();
        if offline.has(place, folder) && !offline.folders(place).contains(folder) {
            return Err(self.error(folder, VfsErrorKind::AlreadyExists));
        }
        Ok(offline.begin(place, folder)?)
    }

    /// Keeps what is in a folder below `root`, and says in which file.
    pub fn keep_listing(
        &self,
        root: &VPath,
        folder: &VPath,
        entries: &[Entry],
    ) -> Result<PathBuf, VfsError> {
        let offline = self.offline.as_ref();
        let offline = offline.ok_or_else(|| self.error(folder, VfsErrorKind::Unsupported))?;
        Ok(offline.put_listing(self.remote.place(), root, folder, entries)?)
    }

    /// Where a file below `root` belongs. `None` when nothing may stay here.
    pub fn keep_path(&self, root: &VPath, path: &VPath, version: &Version) -> Option<PathBuf> {
        let offline = self.offline.as_ref()?;
        let name = offline::name_of(&self.key(path, version));
        Some(offline.dir(self.remote.place(), root).join(name))
    }

    /// `now` has every file that belongs to the folder, when all of it could be read.
    pub fn end_keeping(&self, root: &VPath, now: Option<&HashSet<PathBuf>>) {
        let Some(offline) = &self.offline else { return };
        match now {
            Some(now) => offline.end(self.remote.place(), root, now),
            None => offline.pause(self.remote.place()),
        }
    }

    /// Whether the user wants to have this folder, or one above it, on this computer.
    pub fn is_kept(&self, folder: &VPath) -> bool {
        let offline = self.offline.as_ref();
        offline.is_some_and(|offline| offline.has(self.remote.place(), folder))
    }

    /// Whether a file that was listed is on this computer. Does not touch the disk.
    pub fn is_here(&self, path: &VPath) -> bool {
        let Some(version) = lock(&self.known).get(path).cloned() else {
            return false;
        };
        let (place, key) = (self.remote.place(), self.key(path, &version));
        let originals = self.originals.as_ref();
        originals.is_some_and(|originals| originals.has(place, &key))
            || self.offline_path(path, &key).is_some()
    }

    fn offline_path(&self, path: &VPath, key: &SourceKey) -> Option<PathBuf> {
        let offline = self.offline.as_ref()?;
        offline.file(self.remote.place(), path, key)
    }

    /// The file of a folder that is kept.
    fn offline_file(&self, path: &VPath, version: &Version) -> Option<LocalFile> {
        let kept = self.offline_path(path, &self.key(path, version))?;
        let open = |kept: &Path| open_kept(kept, version.clone());
        let file = open(&kept).inspect_err(|error| tracing::debug!(%error, "a kept file is gone"));
        file.ok().filter(|file| file.len() == version.size)
    }

    /// Whether the last request did not reach the server.
    pub fn is_offline(&self) -> bool {
        self.remote.is_offline.load(Ordering::Relaxed)
    }

    /// When the server has told last what is in a folder. `None` for one that was not listed.
    pub fn checked(&self, folder: &VPath) -> Option<SystemTime> {
        lock(&self.checked).get(folder).copied()
    }

    /// See [`Remote::search`].
    pub fn search(
        &self,
        folder: &VPath,
        words: &[String],
        cancel: &Cancel,
    ) -> Result<Option<Vec<(VPath, bool)>>, VfsError> {
        self.remote.search(folder, words, cancel)
    }

    /// What is in a folder now, without a note of it. A search passes thousands of folders.
    pub fn look(&self, folder: &VPath, cancel: &Cancel) -> Result<Vec<Entry>, VfsError> {
        if let Some(entries) = self.list_archive(folder, cancel)? {
            return Ok(entries);
        }
        self.remote.list(folder, cancel)
    }

    /// One small request, which is not repeated.
    pub fn probe(&self, folder: &VPath, cancel: &Cancel) -> Result<(), VfsError> {
        self.remote.stat(folder, cancel).map(drop)
    }

    fn note_folder(&self, folder: &VPath, entries: &[Entry], time: SystemTime) {
        let mut checked = lock(&self.checked);
        if checked.len() >= CHECKED {
            checked.clear();
        }
        checked.insert(folder.clone(), time);
        drop(checked);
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
        let stat = match retrying(cancel, || self.remote.stat(path, cancel)) {
            Err(error) if error.kind.retry() == Retry::AfterReconnect => {
                return self.kept_version(path).ok_or(error);
            }
            stat => stat?,
        };
        if stat.kind == MediaKind::Folder {
            return Err(self.error(path, VfsErrorKind::IsAFolder));
        }
        let version = version(&stat);
        lock(&self.known).insert(path.clone(), version.clone());
        Ok(version)
    }

    /// Of a file in a folder that is kept.
    fn kept_version(&self, path: &VPath) -> Option<Version> {
        let end = path.as_bytes().iter().rposition(|byte| *byte == b'/')?;
        let folder = VPath::remote(&path.as_bytes()[..end.max(1)]);
        let offline = self.offline.as_ref()?;
        let (entries, _) = offline.listing(self.remote.place(), &folder)?;
        let mut entries = entries.iter();
        let entry = entries.find(|entry| join(&folder, &entry.name) == *path)?;
        Some(version(&entry.stat))
    }

    /// The archive that a path goes into, and the rest of the path. `None` for a plain path, also
    /// for one with a folder that only has such a name.
    fn archive(
        &self,
        path: &VPath,
        is_folder: bool,
        cancel: &Cancel,
    ) -> Result<Option<(Arc<Archive>, String)>, VfsError> {
        let Some((at, inner)) = archive::split(path, is_folder) else {
            return Ok(None);
        };
        let version = match self.version(&at, cancel) {
            Err(error) if error.kind == VfsErrorKind::IsAFolder => return Ok(None),
            version => version?,
        };
        let open = || self.open_ranged(&at, Some(&version), cancel);
        let found = self.archives.get(&at, &version, cancel, open)?;
        Ok(Some((found, inner)))
    }

    /// Whether a path goes into an archive that has been looked at. Asks nobody. `is_folder` also
    /// takes the top folder of one.
    pub fn is_in_archive(&self, path: &VPath, is_folder: bool) -> bool {
        archive::split(path, is_folder).is_some_and(|(at, _)| lock(&self.known).contains_key(&at))
    }

    /// Without the notes that are made of a folder of the server.
    fn list_archive(
        &self,
        folder: &VPath,
        cancel: &Cancel,
    ) -> Result<Option<Vec<Entry>>, VfsError> {
        let Some((at, _)) = archive::split(folder, true) else {
            return Ok(None);
        };
        // Another file can have its name by now.
        lock(&self.known).remove(&at);
        let found = self.archive(folder, true, cancel)?;
        found
            .map(|(archive, inner)| archive.list(&inner))
            .transpose()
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
        let remote = Arc::clone(&self.remote) as Arc<dyn Remote>;
        let file = BlockFile::new(remote, path.clone(), version.clone(), len);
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
            originals.and_then(|originals| originals.get(self.remote.place(), &key, Some(size)))
        {
            return Ok(Arc::new(MemorySource::new(bytes).with_version(version)));
        }
        if let Some(kept) = self.offline_file(path, &version) {
            if size > WHOLE {
                return Ok(Arc::new(kept));
            }
            let bytes = whole(&kept, size, cancel)?;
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
        if let Some(entries) = self.list_archive(folder, cancel)? {
            return in_pages(entries, page);
        }
        let entries = retrying(cancel, || self.remote.list(folder, cancel))?;
        let now = SystemTime::now();
        self.note_folder(folder, &entries, now);
        if let Some(listings) = &self.listings {
            listings.put(self.remote.place(), folder, &entries, now);
        }
        in_pages(entries, page)
    }

    fn known_list(&self, folder: &VPath) -> Option<Vec<Entry>> {
        let place = self.remote.place();
        let listings = self.listings.as_ref();
        let kept = listings.and_then(|listings| listings.get(place, folder));
        let kept = kept.or_else(|| self.offline.as_ref()?.listing(place, folder));
        let (entries, time) = kept?;
        // What the server has said in this session is newer.
        if self.checked(folder).is_none_or(|checked| checked <= time) {
            self.note_folder(folder, &entries, time);
        }
        Some(entries)
    }

    fn stat(&self, path: &VPath, cancel: &Cancel) -> Result<Stat, VfsError> {
        if let Some((archive, inner)) = self.archive(path, false, cancel)? {
            return archive.stat(&inner);
        }
        retrying(cancel, || self.remote.stat(path, cancel))
    }

    fn open(
        &self,
        path: &VPath,
        max_bytes: u64,
        cancel: &Cancel,
    ) -> Result<Arc<dyn ByteSource>, VfsError> {
        if let Some((archive, inner)) = self.archive(path, false, cancel)? {
            return archive.open_whole(&inner, max_bytes, cancel);
        }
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
        if let Some((archive, inner)) = self.archive(path, false, cancel)? {
            return archive.open(&inner, cancel);
        }
        let version = match known.filter(|version| version.size.is_some()) {
            Some(version) => version.clone(),
            None => self.version(path, cancel)?,
        };
        if let Some(kept) = self.offline_file(path, &version) {
            return Ok(Arc::new(kept));
        }
        Ok(self.blocks(path, &version)?)
    }

    fn server_thumb(
        &self,
        path: &VPath,
        kind: MediaKind,
        edge: u32,
        cancel: &Cancel,
    ) -> Result<Bytes, VfsError> {
        if archive::split(path, false).is_some() {
            return Err(self.error(path, VfsErrorKind::Unsupported));
        }
        // The file itself is nearer.
        if kind != MediaKind::Folder && self.is_kept(path) && self.is_here(path) {
            return Err(self.error(path, VfsErrorKind::Unsupported));
        }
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
        if archive::split(folder, true).is_some() {
            return Err(self.error(folder, VfsErrorKind::Unsupported));
        }
        self.remote.thumbnails(folder, names, edge, cancel, each)
    }
}

fn in_pages(
    mut entries: Vec<Entry>,
    page: &mut dyn FnMut(ListPage) -> Result<(), VfsError>,
) -> Result<(), VfsError> {
    while entries.len() > PAGE {
        let rest = entries.split_off(PAGE);
        page(ListPage { entries })?;
        entries = rest;
    }
    page(ListPage { entries })
}

fn whole(file: &LocalFile, size: u64, cancel: &Cancel) -> Result<Vec<u8>, VfsError> {
    let mut bytes = vec![0; size as usize];
    let mut there = 0;
    while there < bytes.len() {
        let read = file.read_at(there as u64, &mut bytes[there..], cancel)?;
        if read == 0 {
            return Err(VfsErrorKind::Changed.into());
        }
        there += read;
    }
    Ok(bytes)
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
