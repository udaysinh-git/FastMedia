//! Thumbnails on disk, 14 section 3: one directory for each folder of the user.
//!
//! ```text
//! used                     total size, locked by a process while it writes
//! cleaning                 empty, locked by a process while it makes room or cleans up
//! 3f/3f09..c1/index        one record for each file, with its shape and where its pictures are
//! 3f/3f09..c1/tiny         BC1, 32 x 32, 512 bytes each
//! 3f/3f09..c1/160          BC7 with this long edge, one after the other
//! 3f/3f09..c1/320
//! 3f/3f09..c1/640
//! ```
//!
//! Files only grow. A picture is written before the record that names it, and both have a
//! checksum, so a crash costs the last picture and a wrong place is never shown. Several processes
//! may write, one at a time. Each sees what the others have added when it misses something, and
//! before it writes.

mod folder;
mod index;
mod sum;

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{Read, Seek, SeekFrom, Write};
use std::ops::{Deref, Range};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use fm_core::trace::{self, Stage};
use fm_core::{Location, PixelFormat, Size, SourceKey, ThumbBucket, VPath, Version, Volume};

use folder::{Folder, INDEX, TINY_BYTES};
use index::{Level, Record, Stamp};
use sum::sum;

/// Folders whose index and files stay open.
const OPEN: usize = 64;
/// Read at once, since the thumbnails of a screen lie side by side.
const WINDOW: u64 = 1 << 20;
/// Windows that stay in memory, of all folders together.
const WINDOWS: usize = 12;
/// Another process holds the lock for one picture, or for the end of a clean-up.
const PATIENCE: Duration = Duration::from_millis(100);
/// One that keeps it for longer is left alone for this time, and nothing is stored.
const NOT_AGAIN: Duration = Duration::from_secs(10);

/// Long edge of a stored thumbnail.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum Tier {
    Px160,
    Px320,
    Px640,
}

impl Tier {
    pub const ALL: [Self; 3] = [Self::Px160, Self::Px320, Self::Px640];

    /// The tier that a texture of this size is made of.
    pub const fn of(bucket: ThumbBucket) -> Self {
        match bucket {
            ThumbBucket::Px160 => Self::Px160,
            ThumbBucket::Px320 => Self::Px320,
            ThumbBucket::Px640 => Self::Px640,
        }
    }

    pub const fn edge(self) -> u32 {
        match self {
            Self::Px160 => 160,
            Self::Px320 => 320,
            Self::Px640 => 640,
        }
    }

    const fn index(self) -> usize {
        self as usize
    }

    const fn name(self) -> &'static str {
        match self {
            Self::Px160 => "160",
            Self::Px320 => "320",
            Self::Px640 => "640",
        }
    }
}

/// A part of a larger read, without a copy.
#[derive(Clone)]
pub struct Blob {
    whole: Arc<Vec<u8>>,
    range: Range<usize>,
}

impl Deref for Blob {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.whole[self.range.clone()]
    }
}

/// One tier of a thumbnail as it goes to the GPU.
#[derive(Clone)]
pub struct StoredThumb {
    /// Displayed size of the picture itself.
    pub full_size: Size,
    /// Of a film.
    pub duration: Option<Duration>,
    pub has_alpha: bool,
    /// In pixels. The blocks cover the next multiple of 4.
    pub size: Size,
    /// BC7 in sRGB, premultiplied.
    pub blocks: Blob,
}

/// A thumbnail to be stored, in one or more tiers.
#[derive(Clone, Copy, Debug)]
pub struct NewThumb<'a> {
    pub full_size: Size,
    pub duration: Option<Duration>,
    pub has_alpha: bool,
    /// sRGB with straight alpha.
    pub average: [u8; 4],
    /// 32 x 32 pixels in BC1, 512 bytes.
    pub tiny: &'a [u8],
    /// Size in pixels and blocks of BC7.
    pub levels: &'a [(Tier, Size, &'a [u8])],
}

/// Keeps thumbnails between two runs. Called from decode threads. Everything here may fail and
/// then costs only the time to make the thumbnail again, so no call reports an error.
///
/// A changed file has another version and is not found.
pub trait ThumbStore: Send + Sync {
    fn get(&self, file: &Location, version: &Version, tier: Tier) -> Option<StoredThumb>;

    /// Adds to what is stored for this version, and replaces that of another one.
    fn put(&self, file: &Location, version: &Version, thumb: &NewThumb<'_>);

    /// Keeps that there is nothing to show for this version: a song without a cover, a folder
    /// without pictures.
    fn put_nothing(&self, _file: &Location, _version: &Version) {}

    fn has_nothing(&self, _file: &Location, _version: &Version) -> bool {
        false
    }

    /// Forgets the files of a folder that are gone. Lists the folder, so it is for a quiet moment.
    fn tidy(&self, _folder: &Location) {}

    /// All that is known about the files of a folder, from one read of the index and one of the
    /// tiny pictures. `None` for a folder that was never seen.
    fn known(&self, folder: &Location) -> Option<KnownFolder>;

    /// Whether there is space for thumbnails that nobody has asked for. The last fifth is kept
    /// for those that somebody has, so the others never push them out.
    fn has_room(&self) -> bool {
        true
    }
}

/// What the store knows about a folder without a look at its files. It may be older than they are,
/// see [`KnownThumb::is_for`].
#[derive(Clone)]
pub struct KnownFolder {
    /// Of the pack, for the names of its tiny pictures.
    key: [u8; 16],
    records: HashMap<Arc<[u8]>, Record>,
    tiny: Arc<Vec<u8>>,
}

/// One file of a [`KnownFolder`].
#[derive(Clone)]
pub struct KnownThumb<'a> {
    stamp: Stamp,
    /// Displayed size of the picture itself, so its cell has the right shape at once.
    pub full_size: Size,
    pub duration: Option<Duration>,
    /// sRGB with straight alpha.
    pub average: [u8; 4],
    /// 32 x 32 pixels in BC1, squeezed into the square.
    pub tiny: Option<&'a [u8]>,
    /// Names the pixels of `tiny`, in every run. Known also when the tiny picture is damaged.
    pub tiny_key: Option<SourceKey>,
    /// There is no picture of it.
    pub is_nothing: bool,
    levels: [Option<Size>; 3],
}

impl KnownThumb<'_> {
    pub fn is_for(&self, version: &Version) -> bool {
        self.stamp == Stamp::of(version)
    }

    /// Whether nothing that a listing says speaks against it.
    pub fn may_be_for(&self, size: Option<u64>, mtime_ns: Option<i64>) -> bool {
        let is_same_size = size.zip(self.stamp.size).is_none_or(|(a, b)| a == b);
        let is_same_date = mtime_ns.zip(self.stamp.date).is_none_or(|(a, b)| a == b);
        is_same_size && is_same_date
    }

    pub fn has(&self, tier: Tier) -> bool {
        self.levels[tier.index()].is_some()
    }

    /// Size in pixels of the stored picture, or of the picture itself when this tier is not there.
    /// It has the same shape up to a pixel.
    pub fn size(&self, tier: Tier) -> Size {
        self.levels[tier.index()].unwrap_or(self.full_size)
    }
}

impl KnownFolder {
    /// The last part of the path of a file, or the path inside of an archive.
    pub fn get(&self, name: &[u8]) -> Option<KnownThumb<'_>> {
        self.records.get(name).map(|record| self.thumb(record))
    }

    pub fn iter(&self) -> impl Iterator<Item = (&[u8], KnownThumb<'_>)> {
        let records = self.records.iter();
        records.map(|(name, record)| (&**name, self.thumb(record)))
    }

    pub fn len(&self) -> usize {
        self.records.len()
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    fn thumb(&self, record: &Record) -> KnownThumb<'_> {
        let tiny = record.tiny.and_then(|(slot, checksum)| {
            let start = slot as usize * TINY_BYTES;
            let tiny = self.tiny.get(start..start + TINY_BYTES)?;
            (sum(tiny) == checksum).then_some(tiny)
        });
        let tiny_key = record.tiny.map(|(slot, checksum)| {
            let mut key = self.key;
            key[8..12].copy_from_slice(&slot.to_le_bytes());
            key[12..].copy_from_slice(&checksum.to_le_bytes());
            SourceKey(key)
        });
        KnownThumb {
            tiny_key,
            is_nothing: record.is_nothing,
            levels: record.levels.map(|level| Some(level?.size)),
            stamp: record.stamp,
            full_size: record.full_size,
            duration: record.duration,
            average: record.average,
            tiny,
        }
    }
}

/// Work with the disk since the start.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DiskWork {
    pub opens: u64,
    pub reads: u64,
    pub bytes: u64,
}

#[derive(Default)]
struct Counts {
    opens: AtomicU64,
    reads: AtomicU64,
    bytes: AtomicU64,
}

impl Counts {
    fn read(&self, bytes: usize) {
        self.reads.fetch_add(1, Ordering::Relaxed);
        trace::note(Stage::StoreBytes, bytes as u64);
        self.bytes.fetch_add(bytes as u64, Ordering::Relaxed);
    }
}

/// The store in a folder of the disk.
pub struct PackThumbs {
    shared: Arc<Shared>,
}

struct Shared {
    root: PathBuf,
    limit: AtomicU64,
    counts: Counts,
    /// The one that was used last is at the end.
    packs: Mutex<Vec<Arc<Pack>>>,
    /// `None` where nothing can be written.
    disk: OnceLock<Option<Mutex<Disk>>>,
    /// As this process has seen it last.
    total: AtomicU64,
    windows: Mutex<VecDeque<Window>>,
    /// A thread cleans up.
    is_busy: AtomicBool,
}

struct Disk {
    used: File,
    /// Another process did not let go of the lock.
    waits: Option<Instant>,
}

/// The right to write, for as long as it lives. Taken after the lock of a folder.
struct Writing<'a> {
    disk: MutexGuard<'a, Disk>,
    total: &'a AtomicU64,
}

impl Writing<'_> {
    fn total(&self) -> u64 {
        self.total.load(Ordering::Relaxed)
    }

    fn stored(&mut self, bytes: std::io::Result<u64>) {
        match bytes {
            Ok(bytes) => self.set_total(self.total() + bytes),
            Err(error) => tracing::debug!(%error, "cannot store a thumbnail"),
        }
    }

    fn set_total(&mut self, total: u64) {
        self.total.store(total, Ordering::Relaxed);
        // A wrong number is corrected by the next walk through the store.
        let used = &mut self.disk.used;
        let written = used.seek(SeekFrom::Start(0));
        let _ = written.and_then(|_| used.write_all(&total.to_le_bytes()));
    }
}

impl Drop for Writing<'_> {
    fn drop(&mut self) {
        let _ = self.disk.used.unlock();
    }
}

struct Pack {
    key: [u8; 16],
    dir: PathBuf,
    /// The folder of the user, for the head of the index.
    note: Vec<u8>,
    folder: Mutex<Folder>,
}

struct Window {
    pack: [u8; 16],
    generation: u32,
    tier: Tier,
    start: u64,
    bytes: Arc<Vec<u8>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The folder in its one written form, and the name of the file in it. An archive counts as the
/// folder of what is inside.
fn split(file: &Location) -> (Location, Vec<u8>) {
    let folder = |path: VPath| Location {
        place: file.place,
        path,
        member: None,
    };
    if let Some(member) = &file.member {
        return (tidy(&folder(file.path.clone())), member.0.to_vec());
    }
    if let Some(path) = file.path.as_local() {
        let name = path.file_name().unwrap_or(path.as_os_str());
        let parent = path.parent().unwrap_or(path);
        let name = name.as_encoded_bytes().to_vec();
        return (tidy(&folder(VPath::local(parent))), name);
    }
    let bytes = file.path.as_bytes();
    let bytes = bytes.strip_suffix(b"/").unwrap_or(bytes);
    let cut = bytes.iter().rposition(|byte| *byte == b'/');
    let (parent, name) = cut.map_or((&b""[..], bytes), |cut| (&bytes[..cut], &bytes[cut + 1..]));
    (tidy(&folder(VPath::remote(parent))), name.to_vec())
}

/// Without separators at the end.
fn tidy(folder: &Location) -> Location {
    let path = match folder.path.as_local() {
        Some(path) => VPath::local(path.components().collect::<PathBuf>()),
        None => {
            let bytes = folder.path.as_bytes();
            let end = bytes.iter().rposition(|byte| *byte != b'/');
            VPath::remote(&bytes[..end.map_or(0, |end| end + 1)])
        }
    };
    Location {
        place: folder.place,
        path,
        member: None,
    }
}

impl PackThumbs {
    /// `root` belongs to the store alone. When the files pass `limit` bytes, the folders that were
    /// not used for the longest time lose their thumbnails, the largest ones first.
    pub fn new(root: impl Into<PathBuf>, limit: u64) -> Self {
        Self {
            shared: Arc::new(Shared {
                root: root.into(),
                limit: AtomicU64::new(limit),
                counts: Counts::default(),
                packs: Mutex::default(),
                disk: OnceLock::new(),
                total: AtomicU64::new(0),
                windows: Mutex::default(),
                is_busy: AtomicBool::new(false),
            }),
        }
    }

    pub fn limit(&self) -> u64 {
        self.shared.limit.load(Ordering::Relaxed)
    }

    /// Bytes on the disk. Reads all of it.
    pub fn size(&self) -> u64 {
        let inside = |path: PathBuf| children(&path);
        let packs = children(&self.shared.root).flat_map(|(path, _)| inside(path));
        let files = packs.flat_map(|(path, _)| inside(path));
        files.map(|(_, about)| about.len()).sum()
    }

    /// Removes all thumbnails. Returns false when the store is being cleaned up already, or cannot be
    /// written.
    pub fn clear(&self) -> bool {
        let shared = &self.shared;
        if shared.disk().is_none() {
            return false;
        }
        let Some(cleaning) = shared.cleaning() else {
            return false;
        };
        shared.make_room(0);
        drop(cleaning);
        true
    }

    /// Another limit. What is above it goes now.
    pub fn set_limit(&self, limit: u64) {
        let shared = &self.shared;
        shared.limit.store(limit, Ordering::Relaxed);
        if shared.disk.get().is_some() && shared.is_full() {
            Shared::later(shared, |shared| shared.make_room(shared.goal()));
        }
    }

    pub fn disk_work(&self) -> DiskWork {
        let counts = &self.shared.counts;
        DiskWork {
            opens: counts.opens.load(Ordering::Relaxed),
            reads: counts.reads.load(Ordering::Relaxed),
            bytes: counts.bytes.load(Ordering::Relaxed),
        }
    }
}

impl ThumbStore for PackThumbs {
    fn get(&self, file: &Location, version: &Version, tier: Tier) -> Option<StoredThumb> {
        let shared = &self.shared;
        let writes = shared.disk().is_some();
        let (at, name) = split(file);
        let pack = shared.pack(&at);
        let mut folder = lock(&pack.folder);
        folder.load(&pack.dir, writes, &shared.counts);
        let stamp = Stamp::of(version);
        let find = |folder: &Folder| {
            let record = folder.records.get(&*name)?;
            let is_same = record.stamp == stamp;
            let level = record.levels[tier.index()].filter(|_| is_same)?;
            Some((record.clone(), level))
        };
        let mut found = find(&folder);
        if found.is_none() && folder.is_old(&pack.dir) {
            folder.forget();
            folder.load(&pack.dir, writes, &shared.counts);
            found = find(&folder);
        }
        let (record, level) = found?;
        let blocks = shared.blocks(&pack, &mut folder, tier, &level, writes);
        if blocks.is_none()
            && let Some(record) = folder.records.get_mut(&*name)
        {
            // Made and stored once more.
            record.levels[tier.index()] = None;
        }
        Some(StoredThumb {
            full_size: record.full_size,
            duration: record.duration,
            has_alpha: record.has_alpha,
            size: level.size,
            blocks: blocks?,
        })
    }

    fn put(&self, file: &Location, version: &Version, thumb: &NewThumb<'_>) {
        let shared = &self.shared;
        let is_whole = |(tier, size, blocks): &(Tier, Size, &[u8])| {
            blocks.len() as u64 == PixelFormat::Bc7.bytes(*size)
                && !size.is_empty()
                && size.long_edge() <= tier.edge()
        };
        if thumb.tiny.len() != TINY_BYTES || !thumb.levels.iter().all(is_whole) {
            tracing::warn!("a thumbnail with the wrong size");
            return;
        }
        let (at, name) = split(file);
        let pack = shared.pack(&at);
        let mut folder = lock(&pack.folder);
        let Some(mut writing) = shared.write(&pack, &mut folder) else {
            return;
        };
        let stamp = Stamp::of(version);
        let old = folder.records.get(&*name).filter(|old| old.stamp == stamp);
        let record = Record {
            stamp,
            has_alpha: thumb.has_alpha,
            full_size: thumb.full_size,
            duration: thumb.duration,
            average: thumb.average,
            is_nothing: false,
            tiny: old.and_then(|old| old.tiny),
            levels: old.map_or([None; 3], |old| old.levels),
        };
        let is_new = record.tiny.is_none()
            || thumb
                .levels
                .iter()
                .any(|(tier, ..)| record.levels[tier.index()].is_none());
        if !is_new {
            return;
        }
        let stored = folder.store(&pack.dir, &pack.note, &name, record, thumb, &shared.counts);
        writing.stored(stored);
        drop(writing);
        drop(folder);
        if shared.is_full() {
            Shared::later(shared, |shared| shared.make_room(shared.goal()));
        }
    }

    fn put_nothing(&self, file: &Location, version: &Version) {
        let shared = &self.shared;
        let (at, name) = split(file);
        let pack = shared.pack(&at);
        let mut folder = lock(&pack.folder);
        let Some(mut writing) = shared.write(&pack, &mut folder) else {
            return;
        };
        let record = Record {
            stamp: Stamp::of(version),
            is_nothing: true,
            ..Record::default()
        };
        if folder.records.get(&*name) == Some(&record) {
            return;
        }
        let stored = folder.store_record(&pack.dir, &pack.note, &name, record, &shared.counts);
        writing.stored(stored);
    }

    fn has_nothing(&self, file: &Location, version: &Version) -> bool {
        let shared = &self.shared;
        let writes = shared.disk().is_some();
        let (at, name) = split(file);
        let pack = shared.pack(&at);
        let mut folder = lock(&pack.folder);
        folder.load(&pack.dir, writes, &shared.counts);
        let record = folder.records.get(&*name);
        record.is_some_and(|record| record.is_nothing && record.stamp == Stamp::of(version))
    }

    fn tidy(&self, folder: &Location) {
        let at = tidy(folder);
        // A server says nothing about one file without a request.
        if let Some(path) = at.path.as_local()
            && folder.member.is_none()
            && self.shared.disk().is_some()
        {
            Shared::tidy(&self.shared, &at, path);
        }
    }

    fn has_room(&self) -> bool {
        self.shared.has_room()
    }

    fn known(&self, folder: &Location) -> Option<KnownFolder> {
        let shared = &self.shared;
        let writes = shared.disk().is_some();
        let folder = match &folder.member {
            Some(_) => return None,
            None => tidy(folder),
        };
        let pack = shared.pack(&folder);
        let mut folder = lock(&pack.folder);
        if folder.is_old(&pack.dir) {
            folder.forget();
        }
        folder.load(&pack.dir, writes, &shared.counts);
        if folder.records.is_empty() {
            return None;
        }
        let tiny = folder.read_tiny(&pack.dir, writes, &shared.counts);
        let known = KnownFolder {
            key: pack.key,
            records: folder.records.clone(),
            tiny: Arc::new(tiny.unwrap_or_default()),
        };
        let is_wasteful = writes && folder.worth_a_copy().is_some();
        drop(folder);
        if is_wasteful {
            Shared::later(shared, move |shared| shared.clean_up(&pack));
        }
        Some(known)
    }
}

impl Shared {
    fn has_room(self: &Arc<Self>) -> bool {
        let limit = self.limit.load(Ordering::Relaxed);
        self.disk().is_some() && self.total.load(Ordering::Relaxed) < limit / 5 * 4
    }

    /// The first call opens the store.
    fn disk(self: &Arc<Self>) -> Option<&Mutex<Disk>> {
        let (mut is_first, mut is_new) = (false, false);
        let disk = self.disk.get_or_init(|| {
            fs::create_dir_all(&self.root).ok()?;
            let used = OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(self.root.join("used"))
                .ok()?;
            self.counts.opens.fetch_add(1, Ordering::Relaxed);
            is_first = true;
            is_new = used.metadata().is_ok_and(|about| about.len() < 8);
            Some(Mutex::new(Disk { used, waits: None }))
        });
        let disk = disk.as_ref()?;
        if is_new {
            Self::later(self, Self::begin);
        } else if is_first {
            // Reads the size.
            drop(self.turn(disk));
        }
        Some(disk)
    }

    /// Waits for other processes, but not for one that hangs.
    fn turn<'a>(&'a self, disk: &'a Mutex<Disk>) -> Option<Writing<'a>> {
        let mut disk = lock(disk);
        if disk.waits.is_some_and(|since| since.elapsed() < NOT_AGAIN) {
            return None;
        }
        let start = Instant::now();
        while let Err(error) = disk.used.try_lock() {
            if !matches!(error, TryLockError::WouldBlock) || start.elapsed() > PATIENCE {
                disk.waits = Some(Instant::now());
                return None;
            }
            thread::sleep(Duration::from_millis(1));
        }
        disk.waits = None;
        let mut total = [0; 8];
        let read = disk.used.seek(SeekFrom::Start(0));
        if read.and_then(|_| disk.used.read_exact(&mut total)).is_ok() {
            let total = u64::from_le_bytes(total);
            self.total.store(total, Ordering::Relaxed);
        }
        Some(Writing {
            disk,
            total: &self.total,
        })
    }

    /// The right to write into a folder, which then is as the last process has left it.
    fn write<'a>(self: &'a Arc<Self>, pack: &Pack, folder: &mut Folder) -> Option<Writing<'a>> {
        let writing = self.turn(self.disk()?)?;
        if folder.is_old(&pack.dir) {
            folder.forget();
        }
        folder.load(&pack.dir, true, &self.counts);
        Some(writing)
    }

    /// Its number and its directory.
    fn place(&self, folder: &Location) -> ([u8; 16], PathBuf) {
        let place = folder.place.0.to_le_bytes();
        // A disk that comes back with another letter still has its thumbnails.
        let lasting = folder.path.as_local().map(|path| Location {
            path: Volume::of(path).lasting(path),
            ..folder.clone()
        });
        let folder = lasting.as_ref().unwrap_or(folder);
        let key = SourceKey::new(&place, folder, &Version::default()).0;
        let name: String = key.iter().map(|byte| format!("{byte:02x}")).collect();
        (key, self.root.join(&name[..2]).join(name))
    }

    fn pack(&self, folder: &Location) -> Arc<Pack> {
        let (key, dir) = self.place(folder);
        let mut packs = lock(&self.packs);
        let known = packs.iter().position(|pack| pack.key == key);
        let pack = match known {
            Some(at) => packs.remove(at),
            None => Arc::new(Pack {
                key,
                dir,
                note: folder.path.to_string_lossy().as_bytes().to_vec(),
                folder: Mutex::default(),
            }),
        };
        if packs.len() == OPEN {
            packs.remove(0);
        }
        packs.push(Arc::clone(&pack));
        pack
    }

    /// The blocks of one level, from a larger read that others share.
    fn blocks(
        &self,
        pack: &Pack,
        folder: &mut Folder,
        tier: Tier,
        level: &Level,
        writes: bool,
    ) -> Option<Blob> {
        let (offset, bytes) = (level.offset, level.bytes());
        let start = offset / WINDOW * WINDOW;
        let generation = folder.generation();
        let blob = |whole: &Arc<Vec<u8>>| {
            let from = (offset - start) as usize;
            let range = from..from + bytes as usize;
            let part = whole.get(range.clone())?;
            (sum(part) == level.sum).then(|| Blob {
                whole: Arc::clone(whole),
                range,
            })
        };
        let is_it = |window: &Window| {
            (window.pack, window.generation, window.tier, window.start)
                == (pack.key, generation, tier, start)
        };
        let known = lock(&self.windows)
            .iter()
            .find(|window| is_it(window))
            .map(|window| Arc::clone(&window.bytes));
        if let Some(blob) = known.as_ref().and_then(blob) {
            return Some(blob);
        }
        // The last picture may begin just before the end of the window.
        let largest = u64::from(tier.edge()).pow(2);
        let length = (WINDOW + largest) as usize;
        let read = folder.read_level(&pack.dir, tier, start, length, writes, &self.counts);
        let whole = match read {
            Ok(bytes) => Arc::new(bytes),
            Err(error) => {
                tracing::debug!(%error, "cannot read thumbnails");
                return None;
            }
        };
        let mut windows = lock(&self.windows);
        windows.retain(|window| !is_it(window));
        if windows.len() == WINDOWS {
            windows.pop_front();
        }
        windows.push_back(Window {
            pack: pack.key,
            generation,
            tier,
            start,
            bytes: Arc::clone(&whole),
        });
        drop(windows);
        blob(&whole)
    }

    fn is_full(&self) -> bool {
        self.total.load(Ordering::Relaxed) > self.limit.load(Ordering::Relaxed)
    }

    /// The right to clean up, until the file is closed. Two processes would write the same new files.
    fn cleaning(&self) -> Option<File> {
        let mut options = OpenOptions::new();
        let file = options.write(true).create(true).truncate(false);
        let file = file.open(self.root.join("cleaning")).ok()?;
        file.try_lock().is_ok().then_some(file)
    }

    /// Runs on a thread of its own, one piece of work at a time. What comes in between is noticed
    /// again later.
    fn later(shared: &Arc<Self>, work: impl FnOnce(&Self) + Send + 'static) {
        if shared.is_busy.swap(true, Ordering::AcqRel) {
            return;
        }
        let own = Arc::clone(shared);
        let thread = thread::Builder::new().name("thumb store".into());
        let started = thread.spawn(move || {
            if let Some(_cleaning) = own.cleaning() {
                work(&own);
                tracing::trace!("the store was cleaned up");
            }
            own.is_busy.store(false, Ordering::Release);
        });
        if started.is_err() {
            shared.is_busy.store(false, Ordering::Release);
        }
    }

    /// The first start of this store. Before it there was one file for each thumbnail.
    fn begin(&self) {
        let mut total = 0;
        for (path, about) in children(&self.root).flat_map(|(path, _)| children(&path)) {
            if about.is_dir() {
                total += children(&path).map(|(_, about)| about.len()).sum::<u64>();
            } else {
                let _ = fs::remove_file(path);
            }
        }
        let disk = self.disk.get().and_then(Option::as_ref);
        if let Some(mut writing) = disk.and_then(|disk| self.turn(disk)) {
            // Some of it may have been counted already, which the next walk corrects.
            let total = total.max(writing.total());
            writing.set_total(total);
        }
    }

    /// A tenth of the space is free then.
    fn goal(&self) -> u64 {
        self.limit.load(Ordering::Relaxed) / 10 * 9
    }

    /// Deletes files until at most `goal` bytes are left.
    fn make_room(&self, goal: u64) {
        let mut packs: Vec<(SystemTime, PathBuf)> = children(&self.root)
            .filter(|(_, about)| about.is_dir())
            .flat_map(|(path, _)| children(&path))
            .filter(|(_, about)| about.is_dir())
            .map(|(path, _)| {
                // The date of the index is the day of the last use.
                let used = fs::metadata(path.join(INDEX)).and_then(|about| about.modified());
                (used.unwrap_or(SystemTime::UNIX_EPOCH), path)
            })
            .collect();
        packs.sort_unstable();
        let size = |path: &Path| children(path).map(|(_, about)| about.len()).sum::<u64>();
        let mut total: u64 = packs.iter().map(|(_, path)| size(path)).sum();
        let Some(disk) = self.disk.get().and_then(Option::as_ref) else {
            return;
        };
        for (_, dir) in &packs {
            for tier in Tier::ALL.into_iter().rev() {
                if total <= goal {
                    break;
                }
                let open = self.open_pack(dir);
                let mut unknown = Folder::default();
                let mut folder = open.as_ref().map(|pack| lock(&pack.folder));
                let Some(_writing) = self.turn(disk) else {
                    return;
                };
                let folder = folder.as_deref_mut().unwrap_or(&mut unknown);
                total = total.saturating_sub(folder.drop_level(dir, tier));
            }
        }
        for (_, dir) in &packs {
            if total <= goal {
                break;
            }
            total = total.saturating_sub(self.remove(disk, dir));
        }
        if let Some(mut writing) = self.turn(disk) {
            writing.set_total(total);
        }
    }

    /// Deletes all about one folder. Returns the bytes that are free now.
    fn remove(&self, disk: &Mutex<Disk>, dir: &Path) -> u64 {
        let open = self.open_pack(dir);
        let mut folder = open.as_ref().map(|pack| lock(&pack.folder));
        let Some(_writing) = self.turn(disk) else {
            return 0;
        };
        let bytes = children(dir).map(|(_, about)| about.len()).sum();
        if let Some(folder) = &mut folder {
            folder.forget();
        }
        if fs::remove_dir_all(dir).is_ok() {
            bytes
        } else {
            0
        }
    }

    /// Compares what is stored about a folder with the files that are there.
    fn tidy(shared: &Arc<Self>, at: &Location, path: &Path) {
        let pack = shared.pack(at);
        let known: Vec<Arc<[u8]>> = {
            let mut folder = lock(&pack.folder);
            folder.load(&pack.dir, true, &shared.counts);
            folder.records.keys().cloned().collect()
        };
        // A folder that cannot be read may be back tomorrow.
        let Some(there) = names(path).filter(|_| !known.is_empty()) else {
            return;
        };
        let gone: HashSet<Arc<[u8]>> = known
            .into_iter()
            .filter(|name| !there.contains(&**name) && is_gone(path, name))
            .collect();
        if gone.is_empty() {
            return;
        }
        let folders = there.is_empty().then(|| at.clone()).into_iter();
        let inside = gone.iter().filter_map(|name| {
            // A folder or an archive with thumbnails of its own.
            let name = std::str::from_utf8(name).ok()?;
            let path = VPath::local(path.join(name));
            Some(Location { path, ..at.clone() })
        });
        let dirs: Vec<PathBuf> = folders
            .chain(inside)
            .map(|folder| shared.place(&folder).1)
            .filter(|dir| dir.is_dir())
            .collect();
        let mut folder = lock(&pack.folder);
        folder.forget_files(|name| gone.contains(name));
        drop(folder);
        Self::later(shared, move |shared| {
            let Some(disk) = shared.disk.get().and_then(Option::as_ref) else {
                return;
            };
            let freed: u64 = dirs.iter().map(|dir| shared.remove(disk, dir)).sum();
            if let Some(mut writing) = shared.turn(disk) {
                let total = writing.total().saturating_sub(freed);
                writing.set_total(total);
            }
            shared.clean_up(&pack);
        });
    }

    fn open_pack(&self, dir: &Path) -> Option<Arc<Pack>> {
        let packs = lock(&self.packs);
        packs.iter().find(|pack| pack.dir == dir).cloned()
    }

    /// Writes a folder anew without what has been replaced.
    fn clean_up(&self, pack: &Pack) {
        let mut folder = lock(&pack.folder);
        if folder.is_old(&pack.dir) {
            folder.forget();
            folder.load(&pack.dir, true, &self.counts);
        }
        let Some(copy) = folder.worth_a_copy() else {
            return;
        };
        drop(folder);
        let size = || {
            children(&pack.dir)
                .map(|(_, about)| about.len())
                .sum::<u64>()
        };
        let before = size();
        let result = copy.write(&pack.dir, &pack.note, &self.counts);
        let mut folder = lock(&pack.folder);
        let disk = self.disk.get().and_then(Option::as_ref);
        let Some(mut writing) = disk.and_then(|disk| self.turn(disk)) else {
            return;
        };
        let result = result.and_then(|()| folder.take_over(&pack.dir, &copy, &self.counts));
        if let Err(error) = result {
            tracing::debug!(%error, "thumbnails were not cleaned up");
        }
        let total = (writing.total() + size()).saturating_sub(before);
        writing.set_total(total);
    }
}

/// Windows finds a file by another spelling of its name too.
fn is_gone(folder: &Path, name: &[u8]) -> bool {
    let Ok(name) = std::str::from_utf8(name) else {
        return false;
    };
    let about = fs::symlink_metadata(folder.join(name));
    about.is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
}

/// Of all entries, as they are in the index. `None` for a folder that cannot be read to its end.
fn names(folder: &Path) -> Option<HashSet<Box<[u8]>>> {
    let entries = fs::read_dir(folder).ok()?;
    let name = |entry: std::io::Result<fs::DirEntry>| {
        let name = entry.ok()?.file_name();
        Some(name.as_encoded_bytes().into())
    };
    entries.map(name).collect()
}

/// Asks for each file by its path. What Windows says in the listing itself is out of date for files
/// that are open, often with a size of 0.
fn children(folder: &Path) -> impl Iterator<Item = (PathBuf, fs::Metadata)> + use<> {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    entries.filter_map(|entry| {
        let path = entry.path();
        let about = fs::metadata(&path).ok()?;
        Some((path, about))
    })
}

#[cfg(test)]
mod tests;
