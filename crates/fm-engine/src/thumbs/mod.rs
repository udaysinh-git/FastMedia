//! Thumbnails: which ones are wanted, in which order, and what is known about them.
//!
//! The state is a part of [`Core`] and follows its rules: no threads, no clock. The jobs have
//! slots of their own behind those of the general pool, so a full screen of thumbnails never keeps
//! a neighbour of the open picture waiting.

mod folder;
mod job;
mod known;
mod net_lane;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use fm_cache::ThumbStore;
use fm_core::{
    Cancel, DemandMode, Direction, EntryFlags, GridSource, ItemId, MediaKind, SetId, SetSnapshot,
    SurfaceKey, SurfaceStage, ThumbBucket, Version,
};

use crate::core::{Core, View};
use crate::job::JobId;
use crate::{Event, MediaThumbs, ThumbState};
pub(crate) use folder::Folders;
pub(crate) use job::{Maker, Picture, ThumbDone, ThumbJob, ThumbOutcome, run};
use job::{is_exact, thumb_key};
pub(crate) use known::{KnownSet, Memory, TinyBatch};

/// Models and folders. More of them would only wait for the same disk.
const SLOW_JOBS: usize = 2;

type Wanted = (ItemId, ThumbBucket);

#[derive(Default)]
pub(crate) struct Thumbs {
    pub store: Option<Arc<dyn ThumbStore>>,
    media: Option<Arc<dyn MediaThumbs>>,
    /// Off until the settings are there.
    folders: Folders,
    known: HashMap<Wanted, Known>,
    running: Vec<Running>,
    answers: Arc<net_lane::Answers>,
    /// Fetched from servers before they come into view, or tried.
    ahead: HashSet<Wanted>,
    /// Photos on servers that show the small preview of their camera.
    soft: HashSet<Wanted>,
    /// The renderer has dropped tiny pictures. They come back with the next demand.
    tiny_gone: bool,
}

struct Known {
    state: State,
    /// As the listing had it when the job started.
    version: Option<Version>,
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
    slot: usize,
    pace: Pace,
    cancel: Cancel,
    version: Option<Version>,
}

/// What a job shares its slots with.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum Pace {
    Picture,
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
            Maker::Media(_, MediaKind::Video | MediaKind::Audio) => Self::Film,
            Maker::Media(..) | Maker::Folder(_) => Self::Slow,
            Maker::Server(server) if server.is_film() => Self::ServerFilm,
            Maker::Server(_) => Self::ServerPicture,
            Maker::Ahead(_) => Self::Ahead,
        }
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
    pub(crate) fn schedule_thumbs(&mut self) {
        let wanted = self.wanted_thumbs();
        let current: HashSet<Wanted> = wanted.iter().map(|(_, wanted)| *wanted).collect();
        for job in &self.thumbs.running {
            if !job.pace.is_net() && !current.contains(&job.wanted) {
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
            self.general
        } else {
            self.general.saturating_sub(1).max(1)
        };
        // Next to a film that plays, one is enough.
        let plays = self.views.iter().any(|view| view.demand.media_playing);
        let most = |pace: Pace| match pace {
            Pace::Picture => threads,
            Pace::Film | Pace::Slow if plays => 1,
            // Each takes one thread. The last slot is for the pictures between them.
            Pace::Film => threads.saturating_sub(1).max(SLOW_JOBS).min(threads),
            Pace::Slow => SLOW_JOBS.min(threads),
            // `Room` counts them.
            Pace::ServerPicture | Pace::ServerFilm | Pace::Ahead | Pace::Sharp => usize::MAX,
        };
        let mut room = self.net_room(|wanted| current.contains(wanted), browses);
        let visible = wanted.iter().filter(|(lane, _)| *lane == 0);
        let visible: Vec<Wanted> = visible.map(|(_, wanted)| *wanted).collect();
        for (lane, wanted) in wanted {
            let (item, bucket) = wanted;
            if self.thumbs.known.contains_key(&wanted) {
                continue;
            }
            let running = &self.thumbs.running;
            let is_live = |job: &&Running| {
                job.wanted == wanted && !job.cancel.is_cancelled() && job.pace != Pace::Ahead
            };
            if let Some(job) = running.iter().find(is_live) {
                room.waits |= lane == 0 && job.pace.is_net();
                continue;
            }
            let Some(set) = self.sets.get(&item.set) else {
                continue;
            };
            let Some(maker) = self.maker(&set.snapshot, item) else {
                continue;
            };
            // A folder that was open a moment ago still has its pictures on the GPU.
            if matches!(maker, Maker::Decoder)
                && let Some(version) = set.snapshot.store.version(item.slot)
                && is_exact(&version)
                && let Some(location) = set.snapshot.store.location(item.slot)
                && let key = thumb_key(&location, &version, bucket)
                && gpu.uploader.resident(&key)
            {
                self.know(wanted, State::Ready(key), Some(version));
                continue;
            }
            let pace = Pace::of(&maker);
            let mut slots = if pace.is_net() {
                self.net_slots()
            } else {
                self.general + 1..=self.general + threads
            };
            let Some(slot) = slots.find(|slot| running.iter().all(|job| job.slot != *slot)) else {
                continue;
            };
            // The pictures behind this one do not wait for it. A cancelled one still counts.
            if running.iter().filter(|job| job.pace == pace).count() >= most(pace) {
                continue;
            }
            let store = &set.snapshot.store;
            let (Some(location), version) = (store.location(item.slot), store.version(item.slot))
            else {
                continue;
            };
            if pace.is_net() && !room.take(lane > 0, pace) {
                continue;
            }
            let id = JobId(self.next_id());
            let cancel = Cancel::new();
            self.thumbs.running.push(Running {
                id,
                wanted,
                slot,
                pace,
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
        if browses && !room.waits {
            self.sharpen(&visible, &gpu);
            self.fetch_ahead(&gpu);
        }
    }

    /// In the order in which they are made: the rows on screen from the middle outwards, then one
    /// screen in the direction of travel, then one behind. The number is 0 for those on screen.
    fn wanted_thumbs(&mut self) -> Vec<(u8, Wanted)> {
        let mut wanted = Vec::new();
        let mut hopeless = Vec::new();
        for (range, nav) in self.shown_ranges() {
            {
                let Some(set) = self.sets.get(&range.set) else {
                    continue;
                };
                let snapshot = &set.snapshot;
                let end = range.items.end.min(snapshot.len());
                let start = range.items.start.min(end);
                let screen = end - start;
                let middle = start + screen / 2;
                let below = (end..(end + screen).min(snapshot.len())).map(|at| (at, at - end));
                let above = (start.saturating_sub(screen)..start).map(|at| (at, start - at));
                let (down, up) = match nav.direction {
                    Direction::Forward => (1, 2),
                    Direction::Backward => (2, 1),
                };
                let mut places: Vec<(u8, usize, usize)> = (start..end)
                    .map(|at| (0, at.abs_diff(middle), at))
                    .collect();
                // The rows around it are gone before their thumbnails are there.
                if !nav.held {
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
                    let absent = EntryFlags::PLACEHOLDER | EntryFlags::DELETED;
                    let entry = (item, range.bucket);
                    let can_make = self.maker(snapshot, item).is_some();
                    if can_make && !row.flags.intersects(absent) {
                        wanted.push((lane, entry));
                    } else if !self.thumbs.known.contains_key(&entry) {
                        hopeless.push(entry);
                    }
                }
            }
        }
        // Stable, so the first view wins among equals.
        wanted.sort_by_key(|(lane, _)| *lane);
        for entry in hopeless {
            self.know(entry, State::Failed, None);
        }
        wanted
    }

    /// Who can make the thumbnail of an item.
    fn maker(&self, set: &SetSnapshot, item: ItemId) -> Option<Maker> {
        let kind = set.row(item)?.kind;
        let location = set.store.location(item.slot)?;
        if let Some(job) = self.server_job(&location, kind) {
            return Some(Maker::Server(job));
        }
        if is_decoded(kind) {
            return Some(Maker::Decoder);
        }
        let media = self.thumbs.media.as_ref();
        if kind == MediaKind::Folder {
            let job = self.thumbs.folders.job(&location, media)?;
            return Some(Maker::Folder(job));
        }
        folder::media_for(media, &location, kind)
    }

    pub(crate) fn set_folder_thumbs(&mut self, folders: Folders) {
        if self.thumbs.folders == folders {
            return;
        }
        self.thumbs.folders = folders;
        let mut is_folder = HashSet::new();
        for (item, _) in self.thumbs.known.keys() {
            let set = self.sets.get(&item.set);
            let row = set.and_then(|set| set.snapshot.row(*item));
            if row.is_some_and(|row| row.kind == MediaKind::Folder) {
                is_folder.insert(*item);
            }
        }
        self.forget_thumbs(|(item, _), _| is_folder.contains(item));
    }

    pub(crate) fn set_media_thumbs(&mut self, media: Arc<dyn MediaThumbs>) {
        self.thumbs.media = Some(media);
        self.forget_thumbs(|_, known| known.state == State::Failed);
    }

    /// Writes a state to where the interface reads it.
    fn know(&mut self, wanted: Wanted, state: State, version: Option<Version>) {
        self.thumbs.known.insert(wanted, Known { state, version });
        let shown = match state {
            State::Ready(key) => ThumbState::Ready(key),
            State::Failed => ThumbState::Failed,
            State::NoRoom => return,
        };
        self.out.changes.thumbs.insert(wanted, shown);
        let set = wanted.0.set;
        self.out.changes.push(Event::ThumbsReady { set });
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
        let state = match done.outcome {
            ThumbOutcome::Ready(key, generation) => {
                let here = |gpu: &crate::job::Gpu| {
                    gpu.generation == generation && gpu.uploader.resident(&key)
                };
                if !self.gpu.as_ref().is_some_and(here) {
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
            ThumbOutcome::Failed => State::Failed,
        };
        if let Some(duration) = done.duration {
            let durations = &mut self.out.changes.durations;
            durations.insert(job.wanted.0, duration);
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
        let differs = |old: &Version, new: &Version| {
            matches!((old.size, new.size), (Some(a), Some(b)) if a != b)
                || matches!((old.mtime_ns, new.mtime_ns), (Some(a), Some(b)) if a != b)
        };
        self.forget_thumbs(|(item, _), known| {
            item.set == set
                && known.version.as_ref().is_some_and(|old| {
                    let new = store.version(item.slot);
                    new.is_some_and(|new| differs(old, &new))
                })
        });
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
