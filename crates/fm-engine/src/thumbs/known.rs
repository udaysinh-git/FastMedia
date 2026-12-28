//! What the store knows about an open folder, for its first frame: the shape of every picture and
//! a tiny version of it. One read of the index gives both, long before a file is opened.

use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use fm_cache::{KnownFolder, KnownThumb, ThumbStore, Tier};
use fm_core::{
    EntryFlags, FirstScreen, GridSource, ItemId, Location, MediaKind, Nav, SetId, SetSnapshot,
    Size, SurfaceKey, SurfaceStage, TextureAlpha, TextureClass, TextureDesc, ThumbBucket,
    UploadError, UploadFormat, VisibleRange,
};
use fm_vfs::ListSource;

use super::job::{SRGB_TO_WORKING, as_shown};
use super::stored::first_wanted;
use crate::core::Core;
use crate::job::Gpu;
use crate::{Event, ThumbHint};

/// A folder that is listed waits this long for the index of the store, so that its first frame has
/// pictures. The index of 1,000 files takes a millisecond.
const WAIT: Duration = Duration::from_millis(15);
/// The first screen comes from the store in this time, or it begins with tiny pictures.
const READ: Duration = Duration::from_millis(10);
/// A folder with up to this many items has all of its tiny pictures on the GPU, 1 MB.
const WHOLE: usize = 2048;
/// Screens on each side whose tiny pictures are there, in a larger folder.
const AROUND: usize = 10;

/// Beside each open folder.
#[derive(Default)]
pub(crate) struct Memory {
    /// The cells of the first frame, until the window sends a demand of its own.
    pub first: Option<FirstScreen>,
    /// There are entries to show.
    pub listed: bool,
    known: Option<Arc<KnownSet>>,
    asked: Asked,
    /// Positions whose tiny pictures were sent to the GPU, in this revision of the set.
    filled: (u64, Range<usize>),
}

#[derive(Clone, Copy, Default, Eq, PartialEq)]
enum Asked {
    #[default]
    No,
    Waits,
    /// The folder is listed, and appears without the index at this time.
    WaitsUntil(Duration),
    Done,
    /// The index is here, and the pictures of the first screen are read. Until this time.
    Reads(Duration),
}

/// The records of one folder.
pub(crate) struct KnownSet {
    at: Location,
    folder: KnownFolder,
}

/// Tiny pictures on their way to the GPU.
pub(crate) struct TinyBatch {
    gpu: Gpu,
    pub pictures: Vec<(TextureDesc, Box<[u8]>)>,
}

impl TinyBatch {
    /// Quick, since the bytes are in memory and the interface records the copies.
    pub fn upload(&self) {
        let pictures = self.pictures.iter();
        let pictures: Vec<_> = pictures
            .map(|(desc, rows)| (desc.clone(), &**rows))
            .collect();
        match self.gpu.uploader.upload_all(&pictures) {
            Ok(()) | Err(UploadError::NotReady) => {}
            Err(error) => tracing::debug!(%error, "no room for tiny pictures"),
        }
    }
}

impl Memory {
    /// The store has been asked about the folder and has not answered yet.
    pub fn waits_for_index(&self) -> bool {
        matches!(self.asked, Asked::Waits | Asked::WaitsUntil(_))
    }

    pub fn has(&self, set: &SetSnapshot, item: ItemId, bucket: ThumbBucket) -> bool {
        let known = self.known.as_ref();
        known.is_some_and(|known| known.has(set, item, bucket))
    }
}

impl KnownSet {
    pub fn new(at: Location, folder: KnownFolder) -> Self {
        Self { at, folder }
    }

    /// What the store has about an item, unless the listing says that the file is another one now.
    fn thumb(&self, set: &SetSnapshot, item: ItemId) -> Option<KnownThumb<'_>> {
        let row = set.row(item)?;
        if row.flags.contains(EntryFlags::DELETED) {
            return None;
        }
        let location = set.store.location(item.slot)?;
        let thumb = self.folder.get(self.name(&location)?)?;
        let size = row.size.filter(|_| row.kind != MediaKind::Folder);
        let is_it = !thumb.is_nothing && thumb.may_be_for(size, row.mtime_ns);
        is_it.then_some(thumb)
    }

    /// The store has this size of the file as it is now.
    pub fn has(&self, set: &SetSnapshot, item: ItemId, bucket: ThumbBucket) -> bool {
        let version = set.store.version(item.slot);
        let thumb = self.thumb(set, item);
        thumb
            .zip(version)
            .is_some_and(|(thumb, version)| thumb.is_for(&version) && thumb.has(Tier::of(bucket)))
    }

    /// `None` for a file of another folder, as a set with subfolders has them.
    fn name<'a>(&self, file: &'a Location) -> Option<&'a [u8]> {
        if file.place != self.at.place || file.member.is_some() {
            return None;
        }
        if let (Some(file), Some(at)) = (file.path.as_local(), self.at.path.as_local()) {
            let name = file.file_name()?.as_encoded_bytes();
            return (file.parent()? == at).then_some(name);
        }
        let tidy = |path: &'a [u8]| path.strip_suffix(b"/").unwrap_or(path);
        let path = tidy(file.path.as_bytes());
        let cut = path.iter().rposition(|byte| *byte == b'/')?;
        let at = self.at.path.as_bytes();
        let at = at.strip_suffix(b"/").unwrap_or(at);
        (path[..cut] == *at).then_some(&path[cut + 1..])
    }

    /// The size of the picture itself, and how long a film runs.
    pub fn facts(&self, set: &SetSnapshot, item: ItemId) -> Option<(Size, Option<Duration>)> {
        let thumb = self.thumb(set, item)?;
        let size = as_shown(thumb.full_size, thumb.size(Tier::Px160));
        Some((size, thumb.duration))
    }

    pub fn hint(&self, set: &SetSnapshot, item: ItemId, bucket: ThumbBucket) -> Option<ThumbHint> {
        let thumb = self.thumb(set, item)?;
        Some(ThumbHint {
            size: thumb.size(Tier::of(bucket)),
            tiny: tiny_key(&thumb),
        })
    }
}

fn tiny_key(thumb: &KnownThumb<'_>) -> Option<SurfaceKey> {
    Some(SurfaceKey {
        source: thumb.tiny_key?,
        page: 0,
        stage: SurfaceStage::Tiny,
    })
}

fn desc(key: SurfaceKey) -> TextureDesc {
    TextureDesc {
        key,
        size: Size::new(32, 32),
        format: UploadFormat::Bc1Srgb,
        alpha: TextureAlpha::Premultiplied,
        to_working: SRGB_TO_WORKING,
        mips: false,
        class: TextureClass::Thumb,
    }
}

impl Core {
    /// Reads the index beside the listing.
    pub(crate) fn ask_store(&mut self, id: SetId) {
        let (Some(set), Some(store)) = (self.sets.get_mut(&id), &self.thumbs.store) else {
            return;
        };
        let ListSource::Folder(at) = &set.source else {
            return;
        };
        if set.memory.asked == Asked::No {
            set.memory.asked = Asked::Waits;
            self.out.known.push((id, at.clone(), Arc::clone(store)));
        }
    }

    pub(crate) fn set_thumb_store(&mut self, store: Arc<dyn ThumbStore>) {
        self.thumbs.store = Some(store);
        let folders = self.sets.iter();
        // A file from the system opens its folder in the viewer, which needs none of this.
        let folders = folders.filter(|(_, set)| set.memory.first.is_some());
        let folders: Vec<SetId> = folders.map(|(id, _)| *id).collect();
        for id in folders {
            self.ask_store(id);
        }
    }

    pub(crate) fn store_known(&mut self, id: SetId, folder: Option<KnownFolder>) {
        let Some(set) = self.sets.get_mut(&id) else {
            return;
        };
        set.memory.asked = Asked::Done;
        let (Some(folder), ListSource::Folder(at)) = (folder, &set.source) else {
            return;
        };
        let at = at.clone();
        let known = Arc::new(KnownSet::new(at, folder));
        set.memory.known = Some(Arc::clone(&known));
        // Of an older index there may have been fewer.
        set.memory.filled = Default::default();
        self.out.changes.known.insert(id, known);
        self.out.changes.push(Event::ThumbsReady { set: id });
    }

    /// Whether a folder with entries can be shown now.
    pub(crate) fn may_show(&mut self, id: SetId, now: Duration) -> bool {
        let Some(set) = self.sets.get_mut(&id) else {
            return false;
        };
        let (until, next) = match set.memory.asked {
            Asked::No => return true,
            Asked::Waits => (now + WAIT, Asked::WaitsUntil(now + WAIT)),
            Asked::Done => (now + READ, Asked::Reads(now + READ)),
            asked @ (Asked::WaitsUntil(until) | Asked::Reads(until)) => (until, asked),
        };
        if until <= now {
            return true;
        }
        set.memory.asked = next;
        if matches!(next, Asked::Reads(_)) {
            let Some(set) = self.sets.get(&id).filter(|_| self.gpu.is_some()) else {
                return true;
            };
            let Some(first) = &set.memory.first else {
                return true;
            };
            let first = first_wanted(&set.snapshot, first.items.clone(), first.bucket);
            if !self.waits_for_stored(first) {
                return true;
            }
        }
        self.wake_at(until);
        false
    }

    /// What the windows show, and before that the first screens of folders on their way.
    pub(crate) fn shown_ranges(&self) -> Vec<(VisibleRange, Nav)> {
        let first = self.sets.iter().filter_map(|(id, set)| {
            let first = set.memory.first.as_ref()?;
            let range = VisibleRange {
                set: *id,
                set_rev: set.snapshot.rev,
                items: first.items.clone(),
                bucket: first.bucket,
            };
            Some((range, Nav::default()))
        });
        let shown = self.views.iter().flat_map(|view| {
            let ranges = view.demand.visible.iter();
            ranges.map(|range| (range.clone(), view.demand.nav))
        });
        first.chain(shown).collect()
    }

    /// Sends the tiny pictures of a folder to the GPU, those on screen first.
    pub(crate) fn fill_tiny(&mut self) {
        let Some(gpu) = self.gpu.clone() else {
            return;
        };
        for (range, _) in self.shown_ranges() {
            let Some(set) = self.sets.get_mut(&range.set) else {
                continue;
            };
            let Some(known) = set.memory.known.clone() else {
                continue;
            };
            let snapshot = &set.snapshot;
            let len = snapshot.len();
            let end = range.items.end.min(len);
            let start = range.items.start.min(end);
            let screen = end - start;
            let around = |screens: usize| {
                let room = screens * screen;
                start.saturating_sub(room)..(end + room).min(len)
            };
            let near = around(AROUND / 2);
            let (rev, filled) = &set.memory.filled;
            if *rev == snapshot.rev && filled.start <= near.start && near.end <= filled.end {
                continue;
            }
            let wide = if len <= WHOLE { 0..len } else { around(AROUND) };
            set.memory.filled = (snapshot.rev, wide.clone());
            let places = (start..end).chain(end..wide.end).chain(wide.start..start);
            let mut pictures = Vec::new();
            for item in places.filter_map(|at| snapshot.item_at(at)) {
                let is_folder = |row: fm_core::Row<'_>| row.kind == MediaKind::Folder;
                if !self.thumbs.folders.are_on() && snapshot.row(item).is_some_and(is_folder) {
                    continue;
                }
                let Some(thumb) = known.thumb(snapshot, item) else {
                    continue;
                };
                if let (Some(key), Some(tiny)) = (tiny_key(&thumb), thumb.tiny)
                    && !gpu.uploader.resident(&key)
                {
                    pictures.push((desc(key), tiny.into()));
                }
            }
            if !pictures.is_empty() {
                let gpu = gpu.clone();
                self.out.tiny.push(TinyBatch { gpu, pictures });
            }
        }
    }

    /// The GPU has lost some or all of them, and the next demand brings them back.
    pub(crate) fn forget_tiny(&mut self) {
        for set in self.sets.values_mut() {
            set.memory.filled = Default::default();
        }
    }
}
