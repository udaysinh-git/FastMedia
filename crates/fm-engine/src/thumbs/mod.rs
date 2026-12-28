//! Thumbnails: which ones are wanted, in which order, and what is known about them.
//!
//! The state is a part of [`Core`] and follows its rules: no threads, no clock. The jobs have
//! slots of their own behind those of the general pool, so a full screen of thumbnails never keeps
//! a neighbour of the open picture waiting.

mod folder;
pub(crate) mod index;
mod job;
mod known;
mod net_lane;
mod stored;
#[cfg(test)]
mod tests;

use fm_core::tune;
use std::collections::{HashMap, HashSet};
use std::ops::RangeInclusive;
use std::sync::Arc;
use std::time::Duration;

use fm_cache::ThumbStore;
use fm_core::{
    Cancel, DemandMode, Direction, EntryFlags, GridSource, ItemId, ListState, Location, MediaKind,
    Row, SetId, SetSnapshot, SurfaceKey, SurfaceStage, ThumbBucket, Version,
};

use crate::core::{Core, View};
use crate::job::{Gpu, JobId};
use crate::{Event, MediaThumbs, ThumbFacts, ThumbState};
pub(crate) use folder::Folders;
pub(crate) use job::{Maker, Picture, ThumbDone, ThumbJob, ThumbOutcome, run};
use job::{is_exact, thumb_key};
pub(crate) use known::{KnownSet, Memory, TinyBatch};

/// Screens per second from which on no file is opened for a cell that is about to leave.
const FAST: f32 = 2.0;
/// Seconds in which a scroll covers the way to where it is expected to end.
const LANDING: f32 = 0.1;
/// Models and folders. More of them would only wait for the same disk.
const SLOW_JOBS: usize = 2;

/// These cannot be opened, or only after a download that nobody has asked for.
const ABSENT: EntryFlags = EntryFlags::PLACEHOLDER.union(EntryFlags::DELETED);

type Wanted = (ItemId, ThumbBucket);

/// Which files have a thumbnail. The others have an icon.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ThumbKinds {
    pub pictures: bool,
    pub films: bool,
    pub songs: bool,
    pub models: bool,
    pub documents: bool,
}

impl Default for ThumbKinds {
    fn default() -> Self {
        Self {
            pictures: true,
            films: true,
            songs: true,
            models: true,
            documents: true,
        }
    }
}

impl ThumbKinds {
    fn has(self, kind: MediaKind) -> bool {
        match kind {
            MediaKind::Image => self.pictures,
            MediaKind::Video => self.films,
            MediaKind::Audio => self.songs,
            MediaKind::Model | MediaKind::Splat => self.models,
            MediaKind::Archive | MediaKind::Document => self.documents,
            _ => true,
        }
    }
}

/// A job that takes so long does not look at its limit of 5 seconds.
const STUCK: Duration = Duration::from_secs(60);
/// Threads that may be given up in a session. Each goes on with what it does.
const MAX_ABANDONED: u32 = 4;

#[derive(Default)]
pub(crate) struct Thumbs {
    pub store: Option<Arc<dyn ThumbStore>>,
    media: Option<Arc<dyn MediaThumbs>>,
    /// Off until the settings are there.
    folders: Folders,
    kinds: ThumbKinds,
    known: HashMap<Wanted, Known>,
    /// How often something inside these folders was seen to change. Their date does not tell.
    changed: HashMap<Location, u64>,
    running: Vec<Running>,
    /// When the jobs that use a decoder began.
    begun: HashMap<JobId, Duration>,
    /// Threads that were given up.
    abandoned: u32,
    answers: Arc<net_lane::Answers>,
    /// Fetched from servers before they come into view, or tried.
    ahead: HashSet<Wanted>,
    /// Photos that show the small preview of their camera.
    soft: HashSet<Wanted>,
    /// The renderer has dropped tiny pictures. They come back with the next demand.
    tiny_gone: bool,
    /// Photos without a preview in their first bytes.
    no_head: HashSet<Wanted>,
    /// The index of the store names them, but they could not be read.
    not_stored: HashSet<Wanted>,
    visible: HashSet<Wanted>,
    /// Nothing is missing on screen and next to it, since this time.
    is_calm: bool,
    calm_since: Option<Duration>,
    /// Ready while no window showed them, so nobody was told.
    quiet: HashSet<Wanted>,
}

struct Known {
    state: State,
    /// As the listing had it when the job started.
    version: Option<Version>,
    /// The file is gone or in the cloud, so nothing was tried.
    is_absent: bool,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum State {
    Ready(SurfaceKey),
    Failed,
    /// There was no room on the GPU. Tried again with the next demand, or thumbnails would push
    /// each other out for ever.
    NoRoom,
}

struct Running {
    id: JobId,
    wanted: Wanted,
    /// All that a read from the store brings.
    also: Vec<Wanted>,
    slot: usize,
    pace: Pace,
    cancel: Cancel,
    version: Option<Version>,
}

impl Running {
    /// It is going to bring this one.
    fn is_about(&self, wanted: &Wanted) -> bool {
        let is_it = self.wanted == *wanted || self.also.contains(wanted);
        is_it && !self.cancel.is_cancelled() && self.pace != Pace::Ahead
    }
}

/// What a job shares its slots with.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum Pace {
    Picture,
    /// Many at once from the store.
    Stored,
    /// The first bytes of a photo.
    Head,
    Film,
    /// Models and folders.
    Slow,
    /// These wait for a server and take no decoder.
    ServerPicture,
    ServerFilm,
    /// Many pictures for the store, before they come into view.
    Ahead,
    /// A photo in place of its preview.
    Sharp,
}

impl Pace {
    fn of(maker: &Maker) -> Self {
        match maker {
            Maker::Decoder => Self::Picture,
            Maker::Stored(_) => Self::Stored,
            Maker::Head => Self::Head,
            Maker::Media(_, MediaKind::Video | MediaKind::Audio) => Self::Film,
            Maker::Media(..) | Maker::Folder(_) => Self::Slow,
            Maker::Server(server) if server.is_film() => Self::ServerFilm,
            Maker::Server(_) => Self::ServerPicture,
            Maker::Ahead(_) => Self::Ahead,
        }
    }

    /// By a thread of ours, from a file that is here.
    fn is_decoded_here(self) -> bool {
        matches!(self, Self::Picture | Self::Head | Self::Film | Self::Slow)
    }

    fn is_net(self) -> bool {
        matches!(
            self,
            Self::ServerPicture | Self::ServerFilm | Self::Ahead | Self::Sharp
        )
    }
}

/// A decoder reads these. The thumbnail of a comic or a document is its first page.
fn is_decoded(kind: MediaKind) -> bool {
    matches!(
        kind,
        MediaKind::Image | MediaKind::Archive | MediaKind::Document
    )
}

impl Core {
    /// Cancels what has been scrolled past and starts what is missing.
    pub(crate) fn schedule_thumbs(&mut self, now: Duration) {
        self.give_up_stuck_thumbs(now);
        self.start_thumbs();
        let Thumbs { running, begun, .. } = &mut self.thumbs;
        begun.retain(|id, _| running.iter().any(|job| job.id == *id));
        for job in running.iter().filter(|job| job.pace.is_decoded_here()) {
            begun.entry(job.id).or_insert(now);
        }
        let due = begun.values().min().map(|first| *first + STUCK);
        if let Some(due) = due.filter(|_| self.thumbs.abandoned < MAX_ABANDONED) {
            self.wake_at(due);
        }
    }

    /// Code that never looks at its deadline cannot be stopped. Its thread gets a successor, and its
    /// file shows its icon.
    fn give_up_stuck_thumbs(&mut self, now: Duration) {
        while self.thumbs.abandoned < MAX_ABANDONED {
            let Thumbs { running, begun, .. } = &mut self.thumbs;
            let is_stuck = |job: &Running| begun.get(&job.id).is_some_and(|at| now >= *at + STUCK);
            let Some(index) = running.iter().position(is_stuck) else {
                return;
            };
            let job = running.swap_remove(index);
            job.cancel.cancel();
            self.thumbs.abandoned += 1;
            self.out.abandoned.push(job.slot);
            if self.sets.contains_key(&job.wanted.0.set) {
                self.know(job.wanted, State::Failed, job.version);
            }
        }
    }

    fn start_thumbs(&mut self) {
        let wanted = self.wanted_thumbs();
        let current: HashSet<Wanted> = wanted.iter().map(|(_, wanted)| *wanted).collect();
        for job in &self.thumbs.running {
            // A read from the store is over before it could be stopped.
            let is_wanted = match job.pace {
                Pace::Stored => self.sets.contains_key(&job.wanted.0.set),
                _ => current.contains(&job.wanted),
            };
            if !job.pace.is_net() && !is_wanted {
                job.cancel.cancel();
            }
        }
        let Some(gpu) = self.gpu.clone() else {
            return;
        };
        let is_browser = |view: &View| view.demand.mode == DemandMode::Browser;
        let opens = self.sets.values().any(|set| set.memory.first.is_some());
        let browses = opens || self.views.iter().any(is_browser);
        let threads = if browses {
            self.thumb_threads
        } else {
            self.general.saturating_sub(1).max(1)
        };
        self.take_resident(&wanted, &gpu);
        let all = wanted.iter().map(|(_, wanted)| *wanted);
        self.read_stored(all, threads, &gpu);
        let visible = wanted.iter().filter(|(lane, _)| *lane == 0);
        let visible: Vec<Wanted> = visible.map(|(_, wanted)| *wanted).collect();
        self.look_at_heads(&visible, threads, &gpu);

        // Next to a film that plays, one is enough.
        let plays = self.views.iter().any(|view| view.demand.media_playing);
        let most = |pace: Pace| match pace {
            Pace::Film | Pace::Slow if plays => 1,
            // Each takes one thread. The last slot is for the pictures between them.
            Pace::Film if tune::VIDEO_THUMBS.is_on() => {
                (tune::VIDEO_THUMBS.get() as usize).min(threads)
            }
            Pace::Film => threads.saturating_sub(1).max(SLOW_JOBS).min(threads),
            Pace::Slow => SLOW_JOBS.min(threads),
            Pace::Picture | Pace::Stored | Pace::Head => threads,
            // `Room` counts them.
            Pace::ServerPicture | Pace::ServerFilm | Pace::Ahead | Pace::Sharp => usize::MAX,
        };
        let mut room = self.net_room(|wanted| current.contains(wanted), browses);
        let mut is_calm = true;
        for (lane, wanted) in wanted {
            // The preview of a camera is on screen, and the picture itself follows.
            let is_soft = lane == 0 && self.thumbs.soft.contains(&wanted);
            match self.thumbs.known.get(&wanted).map(|known| known.state) {
                None => {}
                Some(State::Ready(_)) if is_soft => {}
                Some(_) => continue,
            }
            let running = &self.thumbs.running;
            if let Some(job) = running.iter().find(|job| job.is_about(&wanted)) {
                is_calm = false;
                room.waits |= lane == 0 && job.pace.is_net();
                continue;
            }
            if self.is_stored(&wanted) || !self.has_version(wanted.0) {
                is_calm = false;
                continue;
            }
            let Some(set) = self.sets.get(&wanted.0.set) else {
                continue;
            };
            let Some(maker) = self.maker(&set.snapshot, wanted.0) else {
                continue;
            };
            let pace = Pace::of(&maker);
            if is_soft && pace.is_net() {
                continue;
            }
            is_calm = false;
            let slots = if pace.is_net() {
                self.net_slots()
            } else {
                self.thumb_slots(threads)
            };
            let Some(slot) = self.thumb_slot(slots) else {
                continue;
            };
            // The pictures behind this one do not wait for it. A cancelled one still counts.
            if running.iter().filter(|job| job.pace == pace).count() >= most(pace) {
                continue;
            }
            if pace.is_net() && !room.take(lane > 0, pace) {
                continue;
            }
            self.start_thumb(wanted, slot, maker, &gpu);
        }
        if browses && !room.waits {
            self.sharpen(&visible, &gpu);
            self.fetch_ahead(&gpu);
        }
        self.thumbs.is_calm = browses && is_calm;
    }

    fn thumb_slots(&self, threads: usize) -> RangeInclusive<usize> {
        self.general + 1..=self.general + threads
    }

    fn thumb_slot(&self, mut slots: RangeInclusive<usize>) -> Option<usize> {
        let running = &self.thumbs.running;
        slots.find(|slot| running.iter().all(|job| job.slot != *slot))
    }

    fn start_thumb(&mut self, wanted: Wanted, slot: usize, maker: Maker, gpu: &Gpu) {
        let (item, bucket) = wanted;
        let Some(set) = self.sets.get(&item.set) else {
            return;
        };
        let store = &set.snapshot.store;
        let (Some(location), version) = (store.location(item.slot), store.version(item.slot))
        else {
            return;
        };
        let id = JobId(self.next_id());
        let cancel = Cancel::new();
        let also = match &maker {
            Maker::Stored(files) => files.iter().map(|file| file.wanted).collect(),
            _ => Vec::new(),
        };
        self.thumbs.running.push(Running {
            id,
            wanted,
            also,
            slot,
            pace: Pace::of(&maker),
            cancel: cancel.clone(),
            version: version.clone(),
        });
        let job = ThumbJob {
            id,
            location,
            version,
            bucket,
            cancel,
            gpu: gpu.clone(),
            store: self.thumbs.store.clone(),
            maker,
        };
        self.out.thumbs.push((slot, job));
    }

    /// False while a listing has still to find out size and date. Then the store cannot be asked,
    /// and only the file itself would tell.
    fn has_version(&self, item: ItemId) -> bool {
        let Some(set) = self.sets.get(&item.set) else {
            return false;
        };
        // The index of the store may name the very file that would be opened here.
        if set.is_opening() && set.memory.waits_for_index() {
            return false;
        }
        let version = set.snapshot.store.version(item.slot);
        let is_listing = matches!(set.snapshot.state, ListState::Listing { .. });
        !is_listing || version.as_ref().is_some_and(is_exact)
    }

    /// A folder that was open a moment ago still has its pictures on the GPU.
    fn take_resident(&mut self, wanted: &[(u8, Wanted)], gpu: &Gpu) {
        for (_, wanted) in wanted {
            if self.thumbs.known.contains_key(wanted) {
                continue;
            }
            let (item, bucket) = *wanted;
            let Some(set) = self.sets.get(&item.set) else {
                continue;
            };
            let store = &set.snapshot.store;
            // The others have a length too, or are named in another way.
            let kind = set.snapshot.row(item).map(|row| row.kind);
            if kind.is_some_and(|kind| is_decoded(kind) && self.thumbs.kinds.has(kind))
                && let Some(version) = store.version(item.slot).filter(is_exact)
                && let Some(location) = store.location(item.slot)
                && let key = thumb_key(&location, &version, bucket)
                && gpu.uploader.resident(&key)
            {
                self.know(*wanted, State::Ready(key), Some(version));
            }
        }
    }

    /// The previews of cameras, for photos that were never seen. Each costs a few kilobytes of the
    /// file, so the whole screen has one before the first photo is decoded.
    fn look_at_heads(&mut self, visible: &[Wanted], threads: usize, gpu: &Gpu) {
        if tune::EXACT_THUMBS.is_on() {
            return;
        }
        for wanted in visible {
            let thumbs = &self.thumbs;
            if thumbs.known.contains_key(wanted)
                || thumbs.no_head.contains(wanted)
                || thumbs.running.iter().any(|job| job.is_about(wanted))
                || self.is_stored(wanted)
                || !self.has_version(wanted.0)
            {
                continue;
            }
            let Some(set) = self.sets.get(&wanted.0.set) else {
                continue;
            };
            let is_photo = |row: Row<'_>| {
                let is_large = row.size.is_some_and(|size| size >= net_lane::SMALL_JPEG);
                row.kind == MediaKind::Image && is_large && job::is_jpeg(Some(row.name))
            };
            if !set.snapshot.row(wanted.0).is_some_and(is_photo)
                || !matches!(self.maker(&set.snapshot, wanted.0), Some(Maker::Decoder))
            {
                continue;
            }
            let Some(slot) = self.thumb_slot(self.thumb_slots(threads)) else {
                return;
            };
            self.start_thumb(*wanted, slot, Maker::Head, gpu);
        }
    }

    /// In the order in which they are made: the rows on screen from the middle outwards, then one
    /// screen in the direction of travel, then one behind. The number is 0 for those on screen.
    fn wanted_thumbs(&mut self) -> Vec<(u8, Wanted)> {
        let mut wanted = Vec::new();
        let mut hopeless: Vec<(Wanted, bool)> = Vec::new();
        let mut visible = HashSet::new();
        for (range, nav) in self.shown_ranges() {
            let Some(set) = self.sets.get(&range.set) else {
                continue;
            };
            let snapshot = &set.snapshot;
            let len = snapshot.len();
            let end = range.items.end.min(len);
            let start = range.items.start.min(end);
            let screen = end - start;
            // Where the grid is when a file that is opened now is decoded.
            let way = (nav.items_per_second * LANDING) as usize;
            let (from, to) = match nav.direction {
                Direction::Forward => ((start + way).min(len), (end + way).min(len)),
                Direction::Backward => (start.saturating_sub(way), end.saturating_sub(way)),
            };
            let is_fast = nav.items_per_second > FAST * screen as f32;
            let landing = if is_fast { from..to } else { start..end };
            let middle = landing.start + landing.len() / 2;
            let below = (end..(end + screen).min(len)).map(|at| (at, at - end));
            let above = (start.saturating_sub(screen)..start).map(|at| (at, start - at));
            let (down, up) = match nav.direction {
                Direction::Forward => (1, 2),
                Direction::Backward => (2, 1),
            };
            let mut places: Vec<(u8, usize, usize)> = (start..end)
                .chain(landing.clone().filter(|at| !(start..end).contains(at)))
                .map(|at| (0, at.abs_diff(middle), at))
                .collect();
            // The rows around it are gone before their thumbnails are there.
            if !nav.held && !is_fast {
                places.extend(below.map(|(at, distance)| (down, distance, at)));
                places.extend(above.map(|(at, distance)| (up, distance, at)));
            }
            places.sort_unstable();
            for (lane, _, at) in places {
                let Some(item) = snapshot.item_at(at) else {
                    continue;
                };
                let Some(row) = snapshot.row(item) else {
                    continue;
                };
                let entry = (item, range.bucket);
                if (start..end).contains(&at) {
                    visible.insert(entry);
                }
                // The thumbnail of a file that is only in the cloud may be here from before.
                let is_there = !row.flags.intersects(ABSENT)
                    || !row.flags.contains(EntryFlags::DELETED) && self.is_stored(&entry);
                let can_make = self.maker(snapshot, item).is_some();
                if can_make && is_there {
                    // Files are not opened for cells that are about to leave.
                    let stays = !nav.held && landing.contains(&at);
                    if stays || lane > 0 || self.is_stored(&entry) {
                        wanted.push((lane, entry));
                    }
                } else if !self.thumbs.known.contains_key(&entry) {
                    hopeless.push((entry, row.flags.intersects(ABSENT)));
                }
            }
        }
        // Stable, so the first view wins among equals.
        wanted.sort_by_key(|(lane, _)| *lane);
        self.thumbs.visible = visible;
        for (entry, is_absent) in hopeless {
            self.know(entry, State::Failed, None);
            if let Some(known) = self.thumbs.known.get_mut(&entry) {
                known.is_absent = is_absent;
            }
        }
        self.tell_quiet();
        wanted
    }

    /// Who can make the thumbnail of an item.
    fn maker(&self, set: &SetSnapshot, item: ItemId) -> Option<Maker> {
        let kind = set.row(item)?.kind;
        if !self.thumbs.kinds.has(kind) {
            return None;
        }
        let location = set.store.location(item.slot)?;
        if let Some(job) = self.server_job(&location, kind) {
            return Some(Maker::Server(job));
        }
        if is_decoded(kind) {
            return Some(Maker::Decoder);
        }
        let media = self.thumbs.media.as_ref();
        if kind == MediaKind::Folder {
            let mut job = self.thumbs.folders.job(&location, media)?;
            job.changed = self.thumbs.changed.get(&location).copied();
            return Some(Maker::Folder(job));
        }
        folder::media_for(media, &location, kind)
    }

    pub(crate) fn set_folder_thumbs(&mut self, folders: Folders) {
        if self.thumbs.folders == folders {
            return;
        }
        self.thumbs.folders = folders;
        self.forget_kinds(|kind| kind == MediaKind::Folder);
    }

    pub(crate) fn set_thumb_kinds(&mut self, kinds: ThumbKinds) {
        let old = std::mem::replace(&mut self.thumbs.kinds, kinds);
        self.forget_kinds(|kind| old.has(kind) != kinds.has(kind));
        if old != kinds {
            self.index_all_again();
        }
    }

    fn forget_kinds(&mut self, which: impl Fn(MediaKind) -> bool) {
        let mut forgotten = HashSet::new();
        for (item, _) in self.thumbs.known.keys() {
            let set = self.sets.get(&item.set);
            let row = set.and_then(|set| set.snapshot.row(*item));
            if row.is_some_and(|row| which(row.kind)) {
                forgotten.insert(*item);
            }
        }
        self.forget_thumbs(|(item, _), _| forgotten.contains(item));
    }

    pub(crate) fn set_media_thumbs(&mut self, media: Arc<dyn MediaThumbs>) {
        self.thumbs.media = Some(media);
        self.forget_thumbs(|_, known| known.state == State::Failed);
    }

    /// Writes a state to where the interface reads it.
    fn know(&mut self, wanted: Wanted, state: State, version: Option<Version>) {
        let known = Known {
            state,
            version,
            is_absent: false,
        };
        self.thumbs.known.insert(wanted, known);
        let shown = match state {
            State::Ready(key) => ThumbState::Ready(key),
            State::Failed => ThumbState::Failed,
            State::NoRoom => return,
        };
        self.out.changes.thumbs.insert(wanted, shown);
        self.thumbs.quiet.insert(wanted);
    }

    /// Wakes the interface when a thumbnail on screen has changed. Those beside it are found when
    /// they come into view, and those of a folder that opens come with the folder.
    pub(crate) fn tell_quiet(&mut self) {
        let Thumbs { quiet, visible, .. } = &mut self.thumbs;
        let mut sets = HashSet::new();
        quiet.retain(|wanted| {
            let set = wanted.0.set;
            let Some(open) = self.sets.get(&set) else {
                return false;
            };
            let tell = visible.contains(wanted) && !open.is_opening();
            if tell {
                sets.insert(set);
            }
            !tell
        });
        for set in sets {
            self.out.changes.push(Event::ThumbsReady { set });
        }
    }

    pub(crate) fn thumb_done(&mut self, done: ThumbDone) {
        let running = &mut self.thumbs.running;
        let Some(index) = running.iter().position(|job| job.id == done.job) else {
            return;
        };
        let job = running.swap_remove(index);
        if !self.sets.contains_key(&job.wanted.0.set) {
            return;
        }
        if job.pace == Pace::Stored {
            self.store_read(&job, done.more);
            return;
        }
        let is_soft = self.thumbs.soft.contains(&job.wanted);
        let state = match done.outcome {
            ThumbOutcome::NoPreview => {
                self.thumbs.no_head.insert(job.wanted);
                return;
            }
            ThumbOutcome::Ready(key, generation) => {
                if !self.is_on_gpu(&key, generation) {
                    return;
                }
                if key.stage == SurfaceStage::Thumb(job.wanted.1) {
                    self.thumbs.soft.remove(&job.wanted);
                } else {
                    self.thumbs.soft.insert(job.wanted);
                }
                State::Ready(key)
            }
            // The preview is better than nothing.
            _ if job.pace == Pace::Sharp => {
                if !job.cancel.is_cancelled() {
                    self.thumbs.soft.remove(&job.wanted);
                }
                return;
            }
            ThumbOutcome::NoRoom => State::NoRoom,
            ThumbOutcome::Cancelled => return,
            // The next job knows more than one that nobody wanted any more.
            ThumbOutcome::Failed if job.cancel.is_cancelled() => return,
            ThumbOutcome::Failed if is_soft => {
                self.thumbs.soft.remove(&job.wanted);
                return;
            }
            ThumbOutcome::Failed => State::Failed,
        };
        if let Some(duration) = done.duration {
            let durations = &mut self.out.changes.durations;
            durations.insert(job.wanted.0, duration);
        }
        if done.facts != ThumbFacts::default() {
            self.out.changes.facts.insert(job.wanted.0, done.facts);
        }
        self.know(job.wanted, state, job.version);
    }

    /// Before each new demand.
    pub(crate) fn retry_thumbs(&mut self) {
        let known = &mut self.thumbs.known;
        known.retain(|_, known| known.state != State::NoRoom);
        if std::mem::take(&mut self.thumbs.tiny_gone) {
            self.forget_tiny();
        }
    }

    /// The renderer has dropped these textures.
    pub(crate) fn thumbs_evicted(&mut self, keys: &[SurfaceKey]) {
        self.thumbs.tiny_gone |= keys.iter().any(|key| key.stage == SurfaceStage::Tiny);
        let keys: HashSet<&SurfaceKey> = keys.iter().collect();
        for (wanted, known) in &mut self.thumbs.known {
            if matches!(known.state, State::Ready(key) if keys.contains(&key)) {
                known.state = State::NoRoom;
                let changes = &mut self.out.changes.thumbs;
                changes.insert(*wanted, ThumbState::Pending);
            }
        }
    }

    /// The device has changed or is gone.
    pub(crate) fn forget_thumb_textures(&mut self) {
        self.forget_thumbs(|_, known| known.state != State::Failed);
        self.forget_tiny();
    }

    /// Tries again where nothing could be made.
    pub(crate) fn refresh_thumbs(&mut self, set: SetId) {
        self.forget_thumbs(|(item, _), known| item.set == set && known.state == State::Failed);
    }

    pub(crate) fn close_thumbs(&mut self, set: SetId) {
        self.thumbs.known.retain(|(item, _), _| item.set != set);
        self.thumbs.ahead.retain(|(item, _)| item.set != set);
        self.thumbs.soft.retain(|(item, _)| item.set != set);
        self.thumbs.no_head.retain(|(item, _)| item.set != set);
        self.thumbs.not_stored.retain(|(item, _)| item.set != set);
        self.thumbs.quiet.retain(|(item, _)| item.set != set);
        self.out
            .changes
            .thumbs
            .retain(|(item, _), _| item.set != set);
    }

    /// A listing has seen new versions of the files.
    pub(crate) fn check_thumb_versions(&mut self, set: SetId) {
        let Some(store) = self.sets.get(&set).map(|set| &set.snapshot.store) else {
            return;
        };
        let store = Arc::clone(store);
        // A file has come from the cloud. Nobody has opened it before, so there was no version.
        self.forget_thumbs(|(item, _), known| {
            let row = store.row(item.slot).filter(|_| item.set == set);
            known.state == State::Failed
                && known.is_absent
                && row.is_some_and(|row| !row.flags.intersects(ABSENT))
        });
        let differs = |old: &Version, new: &Version| {
            matches!((old.size, new.size), (Some(a), Some(b)) if a != b)
                || matches!((old.mtime_ns, new.mtime_ns), (Some(a), Some(b)) if a != b)
        };
        self.renew_thumbs(|(item, _), old| {
            item.set == set
                && old.is_some_and(|old| {
                    let new = store.version(item.slot);
                    new.is_some_and(|new| differs(old, &new))
                })
        });
    }

    /// Makes the tiles of these folders again.
    pub(crate) fn folder_thumbs_changed(&mut self, folders: &[Location]) {
        if !self.thumbs.folders.are_on() {
            return;
        }
        for folder in folders {
            *self.thumbs.changed.entry(folder.clone()).or_default() += 1;
        }
        let running = self.thumbs.running.iter().map(|job| job.wanted.0);
        let items = self.thumbs.known.keys().map(|(item, _)| *item);
        let is_changed = |item: &ItemId| {
            let snapshot = &self.sets.get(&item.set)?.snapshot;
            let row = snapshot.row(*item)?;
            let is_folder = row.kind == MediaKind::Folder;
            Some(is_folder && folders.contains(&snapshot.store.location(item.slot)?))
        };
        let changed = items.chain(running);
        let changed: HashSet<ItemId> = changed
            .filter(|item| is_changed(item) == Some(true))
            .collect();
        self.renew_thumbs(|(item, _), _| changed.contains(item));
    }

    /// The old ones stay on screen until the new ones are there.
    fn renew_thumbs(&mut self, which: impl Fn(&Wanted, Option<&Version>) -> bool) {
        for job in &self.thumbs.running {
            if which(&job.wanted, job.version.as_ref()) {
                job.cancel.cancel();
            }
        }
        let known = &mut self.thumbs.known;
        known.retain(|wanted, known| !which(wanted, known.version.as_ref()));
    }

    fn forget_thumbs(&mut self, which: impl Fn(&Wanted, &Known) -> bool) {
        let changes = &mut self.out.changes.thumbs;
        self.thumbs.known.retain(|wanted, known| {
            let forget = which(wanted, known);
            if forget {
                changes.insert(*wanted, ThumbState::Pending);
            }
            !forget
        });
    }

    pub(crate) fn stop_thumbs(&self) {
        for job in &self.thumbs.running {
            job.cancel.cancel();
        }
    }
}
