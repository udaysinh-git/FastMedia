//! Thumbnails on disk, 14 section 3: one directory for each folder of the user.
//!
//! ```text
//! used                     total size, locked by the process that writes
//! 3f/3f09..c1/index        one record for each file, with its shape and where its pictures are
//! 3f/3f09..c1/tiny         BC1, 32 x 32, 512 bytes each
//! 3f/3f09..c1/160          BC7 with this long edge, one after the other
//! 3f/3f09..c1/320
//! 3f/3f09..c1/640
//! ```
//!
//! Files only grow. A picture is written before the record that names it, and both have a
//! checksum, so a crash costs the last picture and a wrong place is never shown. One process
//! writes. Others read, and see what the writer has added when they miss something.

mod folder;
mod index;
mod sum;

use std::collections::{HashMap, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::ops::{Deref, Range};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, SystemTime};

use fm_core::trace::{self, Stage};
use fm_core::{Location, PixelFormat, Size, SourceKey, ThumbBucket, VPath, Version};

use folder::{Folder, INDEX, TINY_BYTES};
use index::{Level, Record, Stamp};
use sum::sum;

/// Folders whose index and files stay open.
const OPEN: usize = 64;
/// Read at once, since the thumbnails of a screen lie side by side.
const WINDOW: u64 = 1 << 20;
/// Windows that stay in memory, of all folders together.
const WINDOWS: usize = 12;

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
    limit: u64,
    counts: Counts,
    state: Mutex<State>,
    windows: Mutex<VecDeque<Window>>,
    /// A thread cleans up.
    is_busy: AtomicBool,
}

#[derive(Default)]
struct State {
    /// The one that was used last is at the end.
    packs: Vec<Arc<Pack>>,
    asked: bool,
    /// Locked for as long as this process may write.
    used: Option<File>,
    total: u64,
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
                limit,
                counts: Counts::default(),
                state: Mutex::default(),
                windows: Mutex::default(),
                is_busy: AtomicBool::new(false),
            }),
        }
    }

    pub fn limit(&self) -> u64 {
        self.shared.limit
    }

    /// Bytes on the disk. Reads all of it.
    pub fn size(&self) -> u64 {
        let inside = |path: PathBuf| children(&path);
        let packs = children(&self.shared.root).flat_map(|(path, _)| inside(path));
        let files = packs.flat_map(|(path, _)| inside(path));
        files.map(|(_, about)| about.len()).sum()
    }

    /// Removes all thumbnails. Returns false when another process has the store, which would go on
    /// with what it knows.
    pub fn clear(&self) -> bool {
        let is_ours = self.shared.may_write(true);
        if is_ours {
            self.shared.make_room(0);
        }
        is_ours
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
        let writes = shared.may_write(false);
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
        if found.is_none() && !writes && folder.is_old(&pack.dir) {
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
        if !shared.may_write(true) {
            return;
        }
        let (at, name) = split(file);
        let pack = shared.pack(&at);
        let mut folder = lock(&pack.folder);
        folder.load(&pack.dir, true, &shared.counts);
        let stamp = Stamp::of(version);
        let old = folder.records.get(&*name).filter(|old| old.stamp == stamp);
        let record = Record {
            stamp,
            has_alpha: thumb.has_alpha,
            full_size: thumb.full_size,
            duration: thumb.duration,
            average: thumb.average,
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
        drop(folder);
        match stored {
            Ok(bytes) => shared.account(bytes),
            Err(error) => tracing::debug!(%error, "cannot store a thumbnail"),
        }
        if shared.is_full() {
            Shared::later(shared, |shared| shared.make_room(shared.limit / 10 * 9));
        }
    }

    fn has_room(&self) -> bool {
        self.shared.has_room()
    }

    fn known(&self, folder: &Location) -> Option<KnownFolder> {
        let shared = &self.shared;
        let writes = shared.may_write(false);
        let folder = match &folder.member {
            Some(_) => return None,
            None => tidy(folder),
        };
        let pack = shared.pack(&folder);
        let mut folder = lock(&pack.folder);
        if !writes && folder.is_old(&pack.dir) {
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
        self.may_write(true) && lock(&self.state).total < self.limit / 5 * 4
    }

    /// Whether this process is the one that writes. The first call asks, and later ones only when
    /// something is to be written, as the other process may have ended.
    fn may_write(self: &Arc<Self>, is_needed: bool) -> bool {
        let mut state = lock(&self.state);
        if state.used.is_some() {
            return true;
        }
        if state.asked && !is_needed {
            return false;
        }
        state.asked = true;
        if fs::create_dir_all(&self.root).is_err() {
            return false;
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.root.join("used"));
        let Ok(mut file) = file else { return false };
        self.counts.opens.fetch_add(1, Ordering::Relaxed);
        if file.try_lock().is_err() {
            return false;
        }
        let mut total = [0; 8];
        let is_known = file.read_exact(&mut total).is_ok();
        state.total = u64::from_le_bytes(total);
        state.used = Some(file);
        // They were read without the right to write.
        state.packs.clear();
        drop(state);
        if !is_known {
            Self::later(self, Self::begin);
        }
        true
    }

    fn pack(&self, folder: &Location) -> Arc<Pack> {
        let place = folder.place.0.to_le_bytes();
        let key = SourceKey::new(&place, folder, &Version::default()).0;
        let mut state = lock(&self.state);
        let known = state.packs.iter().position(|pack| pack.key == key);
        let pack = match known {
            Some(at) => state.packs.remove(at),
            None => {
                let name: String = key.iter().map(|byte| format!("{byte:02x}")).collect();
                Arc::new(Pack {
                    key,
                    dir: self.root.join(&name[..2]).join(name),
                    note: folder.path.to_string_lossy().as_bytes().to_vec(),
                    folder: Mutex::default(),
                })
            }
        };
        if state.packs.len() == OPEN {
            state.packs.remove(0);
        }
        state.packs.push(Arc::clone(&pack));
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

    fn account(&self, bytes: u64) {
        let mut state = lock(&self.state);
        let total = state.total + bytes;
        self.set_total(&mut state, total);
    }

    fn set_total(&self, state: &mut State, total: u64) {
        state.total = total;
        if let Some(file) = &mut state.used {
            // A wrong number is corrected by the next walk through the store.
            let written = file.seek(SeekFrom::Start(0));
            let _ = written.and_then(|_| file.write_all(&total.to_le_bytes()));
        }
    }

    fn is_full(&self) -> bool {
        lock(&self.state).total > self.limit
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
            work(&own);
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
        let mut state = lock(&self.state);
        // Some of it may have been counted already, which the next walk corrects.
        let total = total.max(state.total);
        self.set_total(&mut state, total);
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
        for (_, dir) in &packs {
            for tier in Tier::ALL.into_iter().rev() {
                if total <= goal {
                    break;
                }
                let open = self.open_pack(dir);
                let mut folder = open.as_ref().map(|pack| lock(&pack.folder));
                if let Some(folder) = &mut folder {
                    folder.drop_level(tier);
                }
                for (path, about) in children(dir) {
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    if folder::is_level(&name, tier) && fs::remove_file(&path).is_ok() {
                        total = total.saturating_sub(about.len());
                    }
                }
            }
        }
        for (_, dir) in &packs {
            if total <= goal {
                break;
            }
            let bytes = size(dir);
            let open = self.open_pack(dir);
            let mut folder = open.as_ref().map(|pack| lock(&pack.folder));
            if let Some(folder) = &mut folder {
                folder.forget();
            }
            if fs::remove_dir_all(dir).is_ok() {
                total = total.saturating_sub(bytes);
            }
        }
        self.set_total(&mut lock(&self.state), total);
    }

    fn open_pack(&self, dir: &Path) -> Option<Arc<Pack>> {
        let state = lock(&self.state);
        state.packs.iter().find(|pack| pack.dir == dir).cloned()
    }

    /// Writes a folder anew without what has been replaced.
    fn clean_up(&self, pack: &Pack) {
        let Some(copy) = lock(&pack.folder).worth_a_copy() else {
            return;
        };
        let size = || {
            children(&pack.dir)
                .map(|(_, about)| about.len())
                .sum::<u64>()
        };
        let before = size();
        let result = copy
            .write(&pack.dir, &pack.note, &self.counts)
            .and_then(|()| lock(&pack.folder).take_over(&pack.dir, &copy, &self.counts));
        if let Err(error) = result {
            tracing::debug!(%error, "thumbnails were not cleaned up");
        }
        let mut state = lock(&self.state);
        let total = (state.total + size()).saturating_sub(before);
        self.set_total(&mut state, total);
    }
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
