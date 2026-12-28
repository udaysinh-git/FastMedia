//! The state of the engine and every decision about it.
//!
//! [`Core`] starts no threads and reads no clock: it gets the time with each step and returns the
//! work to start. The threads around it are in `runtime.rs`, the tests put a simulated clock and
//! fake decoders in their place.

mod picture;
mod schedule;
mod sets;
#[cfg(test)]
mod tests;
mod watch;

use fm_core::tune;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use fm_cache::{DecodedCache, KnownFolder, ThumbStore, budget_for};
use fm_core::{
    Cancel, Demand, DemandMode, FocusItem, FocusNeed, ItemId, Location, Nav, SetId, SetSnapshot,
    Size, SourceKey, SurfaceKey, TextureClass, Uploader, VfsError, ViewId,
};
use fm_vfs::{FolderView, ListRequest, Watched};
use smallvec::{SmallVec, smallvec};

use crate::front::Outbox;
use crate::job::{Done, Gpu, Header, Job, JobId, Outside, Stage};
use crate::memory::Memory;
use crate::thumbs::index::{Index, IndexDone, IndexHost, IndexJob, IndexRules};
use crate::thumbs::{Folders, ThumbDone, ThumbJob, ThumbKinds, Thumbs, TinyBatch};
use crate::{Command, Event, MediaThumbs, OpId};
use picture::Picture;
pub(crate) use sets::Set;

/// Assumed where the system does not tell.
pub(crate) const USUAL_MEMORY: u64 = 8 << 30;

pub(crate) enum Input {
    Command(OpId, Command),
    Demand(ViewId, Box<Demand>),
    CloseView(ViewId),
    /// Something has happened outside that the interface has to know.
    Tell(Event),
    /// Something in these folders is different.
    FoldersChanged(Vec<Location>),
    /// Files with another name now, before and after. Comes before `FoldersChanged`.
    Renamed(Vec<(Location, Location)>),
    /// The user has made these here, so they never wait for him.
    OwnFiles(Vec<Location>),
    Gpu(Arc<dyn Uploader>),
    GpuLost,
    Evicted(Vec<SurfaceKey>),
    Memory(Memory),
    Opened(JobId, Box<Header>),
    /// See `Progress::Decoded`.
    Decoded(JobId),
    Done(Box<Done>),
    ThumbDone(ThumbDone),
    ThumbStore(Arc<dyn ThumbStore>),
    /// The answer to [`Output::known`].
    Known(SetId, Option<KnownFolder>),
    MediaThumbs(Arc<dyn MediaThumbs>),
    FolderThumbs(Folders),
    IndexRules(IndexRules),
    /// See `Engine::decode_again`.
    DecodeAgain,
    IndexHost(IndexHost),
    IndexDone(IndexDone),
    ThumbKinds(ThumbKinds),
    Listed(Run, SetSnapshot),
    ListEnded(Run, Result<(), VfsError>),
    Arranged(Run, SetSnapshot),
}

/// One run of a lister. Answers of an older run are ignored.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub(crate) struct Run {
    pub set: SetId,
    pub number: u64,
}

/// Work for the threads, in the order in which it has to start.
#[derive(Default)]
pub(crate) struct Output {
    pub changes: Outbox,
    /// The thread of this slot does not come back and needs a successor.
    pub abandoned: Vec<usize>,
    /// Slot 0 is the focus thread.
    pub jobs: Vec<(usize, Job)>,
    /// Their slots follow those of the general pool.
    pub thumbs: Vec<(usize, ThumbJob)>,
    /// Thumbnails that nobody has asked for yet, on threads of their own.
    pub index: Vec<(usize, IndexJob)>,
    pub lists: Vec<(Run, ListRequest, Cancel)>,
    /// Folders to look up in the store.
    pub known: Vec<(SetId, Location, Arc<dyn ThumbStore>)>,
    /// Goes to the GPU before the interface hears of `changes`.
    pub tiny: Vec<TinyBatch>,
    pub arrange: Vec<(Run, Arc<SetSnapshot>, FolderView)>,
    /// All folders to watch, when they are other ones than before.
    pub watch: Option<Vec<Watched>>,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
struct PicId(u32);

pub(crate) struct View {
    /// `None` for a file that was opened before any window asked for it.
    id: Option<ViewId>,
    pub demand: Box<Demand>,
    /// When the last new focus came.
    focus_at: Duration,
}

struct Running {
    id: JobId,
    pic: PicId,
    stage: Stage,
    slot: usize,
    cancel: Cancel,
    /// What the renderer was told about a texture of this job.
    class: TextureClass,
    /// The thread has to be back by then.
    due: Option<Duration>,
}

impl Running {
    fn is_live(&self) -> bool {
        !self.cancel.is_cancelled()
    }
}

pub(crate) struct Core {
    canvas: Size,
    pub(crate) outside: Arc<dyn Outside>,
    /// Slots of the general pool.
    pub(crate) general: usize,
    /// Slots for thumbnails while a grid is in front.
    pub(crate) thumb_threads: usize,
    cache: DecodedCache,
    fixed_capacity: bool,
    memory: u64,
    pub(crate) gpu: Option<Gpu>,
    generation: u32,
    pub(crate) views: Vec<View>,
    pub(crate) sets: HashMap<SetId, Set>,
    runs: u64,
    items: HashMap<(ItemId, u32), PicId>,
    places: HashMap<(Location, u32), PicId>,
    keys: HashMap<(SourceKey, u32), PicId>,
    pics: HashMap<PicId, Picture>,
    jobs: Vec<Running>,
    last_id: u64,
    abandoned: u32,
    timer: Option<Duration>,
    pub(crate) out: Output,
    pub(crate) thumbs: Thumbs,
    pub(crate) index: Index,
    watch: watch::State,
}

impl Core {
    pub fn new(
        canvas: Size,
        cache_bytes: Option<u64>,
        general: usize,
        outside: Arc<dyn Outside>,
    ) -> Self {
        Self {
            canvas,
            outside,
            general,
            thumb_threads: general,
            cache: DecodedCache::new(cache_bytes.unwrap_or(budget_for(USUAL_MEMORY))),
            fixed_capacity: cache_bytes.is_some(),
            memory: USUAL_MEMORY,
            gpu: None,
            generation: 0,
            views: Vec::new(),
            sets: HashMap::new(),
            runs: 0,
            items: HashMap::new(),
            places: HashMap::new(),
            keys: HashMap::new(),
            pics: HashMap::new(),
            jobs: Vec::new(),
            last_id: 0,
            abandoned: 0,
            timer: None,
            out: Output::default(),
            thumbs: Thumbs::default(),
            index: Index::default(),
            watch: watch::State::default(),
        }
    }

    /// Takes in what has happened and says what to do about it. `now` never runs backwards.
    pub fn step(&mut self, now: Duration, inputs: impl IntoIterator<Item = Input>) -> Output {
        for input in inputs {
            self.take(now, input);
        }
        self.schedule(now);
        self.schedule_thumbs(now);
        self.read_nearby(now);
        self.show_opened(now);
        self.fill_tiny();
        self.tell_quiet();
        self.look_ahead(now);
        self.out.watch = self.folders_to_watch();
        std::mem::take(&mut self.out)
    }

    /// When [`Core::step`] has to run again although nothing happens. `None` at rest.
    pub fn timer(&self) -> Option<Duration> {
        self.timer
    }

    /// Asks all work to stop. Nothing may be started afterwards.
    pub fn stop(&mut self) {
        for job in &self.jobs {
            job.cancel.cancel();
        }
        self.stop_thumbs();
        self.stop_index();
        for set in self.sets.values() {
            set.stop();
        }
    }

    /// Whether a picture for the viewer is being made.
    pub(crate) fn is_decoding(&self) -> bool {
        self.jobs.iter().any(Running::is_live)
    }

    pub(crate) fn next_id(&mut self) -> u64 {
        self.last_id += 1;
        self.last_id
    }

    pub(crate) fn wake_at(&mut self, time: Duration) {
        self.timer = Some(self.timer.map_or(time, |timer| timer.min(time)));
    }

    fn take(&mut self, now: Duration, input: Input) {
        match input {
            Input::Command(op, command) => self.command(now, op, command),
            Input::Demand(view, demand) => {
                self.acted(now);
                self.set_demand(now, view, demand);
            }
            Input::CloseView(view) => self.views.retain(|v| v.id != Some(view)),
            Input::Tell(event) => {
                // The disk is busy with files of the user.
                if matches!(event, Event::FileProgress { .. }) {
                    self.acted(now);
                }
                self.out.changes.push(event);
            }
            Input::FoldersChanged(folders) => self.folders_changed(&folders),
            Input::Renamed(files) => self.renamed(files),
            Input::OwnFiles(files) => self.own_files(&files),
            Input::Gpu(uploader) => {
                self.generation += 1;
                self.gpu = Some(Gpu {
                    generation: self.generation,
                    uploader,
                });
                self.forget_textures();
            }
            Input::GpuLost => {
                self.gpu = None;
                self.forget_textures();
            }
            Input::Evicted(keys) => {
                self.evicted(&keys);
                self.thumbs_evicted(&keys);
            }
            Input::Memory(memory) => self.measured(memory),
            Input::Opened(job, header) => self.opened(now, job, *header),
            Input::Decoded(job) => {
                if let Some(job) = self.jobs.iter_mut().find(|j| j.id == job && j.is_live()) {
                    job.due = None;
                }
            }
            Input::Done(done) => self.done(now, *done),
            Input::ThumbDone(done) => self.thumb_done(done),
            Input::ThumbStore(store) => self.set_thumb_store(store),
            Input::Known(set, folder) => self.store_known(set, folder),
            Input::FolderThumbs(folders) => self.set_folder_thumbs(folders),
            Input::IndexRules(rules) => self.set_index_rules(rules),
            Input::DecodeAgain => self.decode_again(),
            Input::IndexHost(host) => self.set_index_host(host),
            Input::IndexDone(done) => self.index_done(now, done),
            Input::ThumbKinds(kinds) => self.set_thumb_kinds(kinds),
            Input::MediaThumbs(media) => self.set_media_thumbs(media),
            Input::Listed(run, snapshot) => self.listed(run, snapshot),
            Input::ListEnded(run, result) => {
                self.list_ended(run, result);
                self.list_once_more(run.set);
            }
            Input::Arranged(run, snapshot) => self.arranged(run, snapshot),
        }
    }

    fn measured(&mut self, memory: Memory) {
        self.memory = memory.total;
        if !self.fixed_capacity {
            let capacity = match tune::MEMORY_MB.bytes() {
                0 => budget_for(memory.total),
                chosen => chosen,
            };
            self.cache.set_capacity(capacity);
        }
        self.cache.check_pressure(memory.available, memory.total);
    }

    fn set_demand(&mut self, now: Duration, id: ViewId, demand: Box<Demand>) {
        self.retry_thumbs();
        let position = |view: &FocusItem| (view.item, view.page);
        let known = self.views.iter_mut().find(|view| view.id == Some(id));
        let (moved, zoomed) = match &known {
            Some(view) if demand.rev < view.demand.rev => return,
            Some(view) => {
                let (old, new) = (&view.demand.focus, &demand.focus);
                let full = |focus: &[FocusItem]| focus.iter().any(|f| f.need != FocusNeed::Fit);
                (
                    !old.iter().map(position).eq(new.iter().map(position)),
                    full(new) && !full(old),
                )
            }
            None => (true, true),
        };
        // From here on the window says what it shows.
        for range in &demand.visible {
            if let Some(set) = self.sets.get_mut(&range.set) {
                set.memory.first = None;
                set.visible.set(range.items.clone());
            }
        }
        let focus = demand.focus.clone();
        match known {
            Some(view) => {
                view.demand = demand;
                if moved {
                    view.focus_at = now;
                }
            }
            None => self.views.push(View {
                id: Some(id),
                demand,
                focus_at: now,
            }),
        }
        // The window has taken over the file that was opened for it.
        self.views
            .retain(|view| view.id.is_some() || !focus.iter().any(|f| view.is_in(f.item.set)));
        if moved {
            for picture in self.pics.values_mut() {
                picture.paused = false;
            }
        }
        for item in &focus {
            let Some(id) = self.picture_of(item.item, item.page) else {
                continue;
            };
            if let Some(picture) = self.pics.get_mut(&id) {
                if moved {
                    picture.try_again();
                }
                if moved || zoomed {
                    picture.full_failed = false;
                }
            }
            if moved {
                self.came(id);
            }
        }
    }

    /// Starts to decode an opened file before a window asks for it.
    fn expect(&mut self, now: Duration, item: ItemId) {
        let focus = FocusItem {
            item,
            page: 0,
            need: FocusNeed::Fit,
        };
        self.views.push(View {
            id: None,
            demand: Box::new(Demand {
                rev: 0,
                mode: DemandMode::Viewer,
                focus: smallvec![focus],
                canvas: self.canvas,
                nav: Nav::default(),
                visible: SmallVec::new(),
                media_playing: false,
            }),
            focus_at: now,
        });
    }
}

impl View {
    fn is_in(&self, set: SetId) -> bool {
        self.demand.focus.iter().any(|focus| focus.item.set == set)
    }
}
