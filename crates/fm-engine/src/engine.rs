use fm_core::tune;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread;
use std::time::Duration;

use fm_cache::{PackThumbs, budget_for};
use fm_config::FolderThumbs;
use fm_core::{
    Cancel, DecodeCtx, Demand, ItemId, Limits, Location, MediaKind, PixelBuf, PlaceId, SetId,
    SetSnapshot, Size, SurfaceKey, ThumbBucket, Uploader, VPath, VfsError, ViewId,
};
use fm_decode::Animation;
use fm_vfs::{FolderView, ListRequest, ListSource, OnScreen};

use crate::core::{Core, Input, USUAL_MEMORY};
use crate::edit::pixels::Original;
use crate::folder_facts::{Facts, FolderFacts};
use crate::job::{Bench, Outside, Rates, RealOutside};
use crate::memory::{DecodeBudget, MemoryProbe, system_memory};
use crate::ops::Ops;
use crate::remotes::{Remotes, Servers, is_remote_url};
use crate::runtime::{self, Shared};
use crate::thumbs::Folders;
use crate::thumbs::index::{IndexHost, IndexRules, IndexStatus, Report};
use crate::{
    Command, Event, ItemView, MediaThumbs, OpId, ThumbFacts, ThumbHint, ThumbKinds, ThumbState,
};

/// Called from any thread when events wait. It must not block, and it must work before the event
/// loop runs. The engine calls it once and then not again before [`Engine::drain`].
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// What the engine has to know before the first file.
#[derive(Clone, Debug)]
pub struct EngineConfig {
    /// The likely canvas in physical pixels. The first decode uses it, as there is no window yet.
    pub canvas: Size,
    /// Bytes for decoded pictures in main memory. `None` takes a sixteenth of the memory, between
    /// 128 MiB and 1 GiB.
    pub cache_bytes: Option<u64>,
}

/// The engine of the process, shared by all windows. Clones are cheap and mean the same engine.
///
/// Every method except [`Engine::shutdown`] may be called on the interface thread inside a frame:
/// none of them waits for a worker, a disk or a decoder. The threads end with the last clone.
#[derive(Clone)]
pub struct Engine {
    handle: Arc<Handle>,
}

struct Handle {
    shared: Arc<Shared>,
    last_op: AtomicU64,
    remotes: Arc<Remotes>,
    ops: Ops,
    facts: Facts,
    index: Arc<Report>,
    thumbs: Mutex<Option<Arc<PackThumbs>>>,
}

impl Drop for Handle {
    fn drop(&mut self) {
        self.shared.stop();
    }
}

impl Engine {
    /// Starts the scheduler and the focus thread and nothing else. Other threads start with their
    /// first work.
    pub fn start(config: EngineConfig, wake: Wake) -> Engine {
        let remotes = Arc::<Remotes>::default();
        let outside = Arc::new(RealOutside(Arc::clone(&remotes)));
        Self::start_inner(config, wake, outside, remotes)
    }

    #[cfg(test)]
    pub(crate) fn start_with(
        config: EngineConfig,
        wake: Wake,
        outside: Arc<dyn Outside>,
    ) -> Engine {
        Self::start_inner(config, wake, outside, Arc::default())
    }

    fn start_inner(
        config: EngineConfig,
        wake: Wake,
        outside: Arc<dyn Outside>,
        remotes: Arc<Remotes>,
    ) -> Engine {
        let memory = system_memory();
        let total = memory.map_or(USUAL_MEMORY, |memory| memory.total);
        let bench = Bench {
            outside: Arc::clone(&outside),
            budget: DecodeBudget::new(config.cache_bytes.unwrap_or(budget_for(total))),
            probe: Mutex::new(Arc::new(system_memory)),
            step_back: OnceLock::new(),
            unplugs: OnceLock::new(),
            rates: Rates::default(),
        };
        let shared = Shared::new(wake, bench);
        if let Some(memory) = memory {
            shared.send(Input::Memory(memory));
        }
        let mut core = Core::new(
            config.canvas,
            config.cache_bytes,
            general_threads(),
            outside,
        );
        core.thumb_threads = thumb_threads();
        let index = Arc::clone(&core.index.report);
        runtime::start(&shared, core);
        let last_op = AtomicU64::new(0);
        Engine {
            handle: Arc::new(Handle {
                shared,
                last_op,
                remotes,
                ops: Ops::default(),
                facts: Facts::default(),
                index,
                thumbs: Mutex::default(),
            }),
        }
    }

    /// Tells the engine how to measure memory. Without a probe it knows the size only on Linux,
    /// and assumes 8 GiB and enough free memory elsewhere. Call it right after the start.
    pub fn set_memory_probe(&self, probe: MemoryProbe) {
        let shared = &self.handle.shared;
        if let Some(memory) = probe() {
            shared.send(Input::Memory(memory));
        }
        *shared
            .bench
            .probe
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = probe;
    }

    /// Runs once on each thread that makes thumbnails, before its first one, to put it behind the
    /// interface. Only the first call counts, and it comes right after the start.
    pub fn set_thumb_priority(&self, step_back: fn()) {
        let _ = self.handle.shared.bench.step_back.set(step_back);
    }

    /// Tells whether a folder lies on a disk that the user may want to unplug. Such a folder is not
    /// held open while it is watched. Only the first call counts, and it comes right after the start.
    pub fn set_unplugs(&self, unplugs: fn(&Path) -> bool) {
        let _ = self.handle.shared.bench.unplugs.set(unplugs);
    }

    /// Where thumbnails are kept between two runs. Before this call they are made anew. The folder
    /// belongs to the engine alone. Above `limit` bytes the thumbnails of the folders that were not
    /// opened for the longest time go.
    pub fn set_thumb_folder(&self, folder: impl Into<PathBuf>, limit: u64) {
        let store = Arc::new(PackThumbs::new(folder, limit));
        *self.thumbs() = Some(Arc::clone(&store));
        self.handle.shared.send(Input::ThumbStore(store));
    }

    /// Another limit for the folder of [`Engine::set_thumb_folder`]. What is above it goes now, on
    /// a thread of its own.
    pub fn set_thumb_limit(&self, limit: u64) {
        if let Some(store) = &*self.thumbs() {
            store.set_limit(limit);
        }
    }

    /// The thumbnails on the disk, to count or remove them on another thread.
    pub fn thumb_store(&self) -> Option<Arc<PackThumbs>> {
        self.thumbs().clone()
    }

    fn thumbs(&self) -> MutexGuard<'_, Option<Arc<PackThumbs>>> {
        let thumbs = self.handle.thumbs.lock();
        thumbs.unwrap_or_else(PoisonError::into_inner)
    }

    /// Who makes the thumbnails of films. Without one they have none.
    pub fn set_media_thumbs(&self, media: Arc<dyn MediaThumbs>) {
        self.handle.shared.send(Input::MediaThumbs(media));
    }

    /// The folder of `--data-dir`, for `connections.toml` and the files that are kept from servers.
    /// Call it before anything opens a server.
    pub fn set_data_dir(&self, folder: Option<PathBuf>) {
        self.handle.remotes.set_data_dir(folder);
    }

    /// The saved servers with their passwords, and the question about unknown host keys. Most of
    /// its methods wait for something, so they do not belong on the interface thread.
    pub fn servers(&self) -> Servers {
        Servers(Arc::clone(&self.handle.remotes))
    }

    /// A device exists. Pictures that were decoded before are uploaded now. Called again with a new
    /// uploader after a device loss, which makes all earlier textures invalid.
    pub fn gpu_ready(&self, uploader: Arc<dyn Uploader>) {
        self.handle.shared.send(Input::Gpu(uploader));
    }

    /// The device is lost. Until the next `gpu_ready` pictures stay in main memory.
    pub fn gpu_lost(&self) {
        self.handle.shared.send(Input::GpuLost);
    }

    /// The renderer has dropped these textures. The engine uploads them again when they are wanted.
    /// May be called from any thread.
    pub fn texture_evicted(&self, keys: &[SurfaceKey]) {
        self.handle.shared.send(Input::Evicted(keys.to_vec()));
    }

    /// Replaces the demand of a view. Of two calls in a row only the last counts.
    pub fn set_demand(&self, view: ViewId, demand: Demand) {
        self.handle.shared.set_demand(view, Box::new(demand));
    }

    /// The view is gone. Work that only this view wanted is cancelled.
    pub fn close_view(&self, view: ViewId) {
        self.handle.shared.close_view(view);
    }

    /// Starts something that takes time. Answers come as events that carry the returned id.
    ///
    /// `OpenFiles` starts to decode the focused file at once, for the canvas in [`EngineConfig`].
    /// The first demand with an item of the new set takes over from there.
    pub fn send(&self, command: Command) -> OpId {
        let op = OpId(self.handle.last_op.fetch_add(1, Ordering::Relaxed) + 1);
        let ops = &self.handle.ops;
        match command {
            Command::File(work) => {
                ops.start(&self.handle.shared, &self.handle.remotes, op, work);
            }
            Command::PauseOp(op) if ops.pause(op) => {}
            Command::AnswerConflict { op, answer } => ops.answer(op, answer),
            Command::CancelOp(op) if ops.cancel(op) => {}
            command => self.handle.shared.send(Input::Command(op, command)),
        }
        op
    }

    /// The state of a set, or `None` when it is closed or never existed. Changes only between two
    /// calls of `drain`.
    pub fn snapshot(&self, set: SetId) -> Option<Arc<SetSnapshot>> {
        self.front(|front| front.snapshot(set))
    }

    /// The best that is there for an item right now. Changes only between two calls of `drain`,
    /// except for `ItemView::pixels`, which the cache can free at any time.
    pub fn view(&self, item: ItemId) -> ItemView {
        self.front(|front| front.view(item))
    }

    /// The thumbnail that is there right now. Asking does not start any work: only the visible
    /// ranges of a demand do, see [`Demand::visible`].
    ///
    /// The grid sends a [`fm_core::VisibleRange`] with the rows on screen, the engine adds the
    /// rows around them and cancels what has left. On [`Event::ThumbsReady`] the grid calls this
    /// for each visible item and draws the key with `fm_scene::ThumbPainter`. The same key given to
    /// `fm_scene::SurfaceStore::frame` makes the frame of a `MediaQuad` for the morph.
    pub fn thumb(&self, item: ItemId, bucket: ThumbBucket) -> ThumbState {
        self.front(|front| front.thumb(item, bucket))
    }

    /// The shape and the tiny picture of a thumbnail that is not `Ready`, when the folder was open
    /// before. Only looks things up, so the grid can ask for each cell.
    pub fn thumb_hint(&self, item: ItemId, bucket: ThumbBucket) -> Option<ThumbHint> {
        self.front(|front| front.hint(item, bucket))
    }

    /// How long a film runs, once its thumbnail is there.
    pub fn duration(&self, item: ItemId) -> Option<Duration> {
        self.front(|front| front.duration(item))
    }

    /// What the thumbnail, or the one of the last time, tells about the file. Only looks things up.
    pub fn thumb_facts(&self, item: ItemId) -> ThumbFacts {
        self.front(|front| front.facts(item))
    }

    /// What a folder shows in the grid. `remote` allows it for folders on servers too. Before this
    /// call they have no thumbnails.
    pub fn set_folder_thumbs(&self, mode: FolderThumbs, remote: bool) {
        let folders = Folders { mode, remote };
        self.handle.shared.send(Input::FolderThumbs(folders));
    }

    /// Which thumbnails are made before anybody asks for them. Before this call and that of
    /// [`Engine::set_index_host`] none are.
    pub fn set_index_rules(&self, rules: IndexRules) {
        self.handle.shared.send(Input::IndexRules(rules));
    }

    /// Decodes the pictures in memory again, for a setting that changes how they are decoded.
    /// Thumbnails stay.
    pub fn decode_again(&self) {
        self.handle.shared.send(Input::DecodeAgain);
    }

    /// What this work has to ask the system.
    pub fn set_index_host(&self, host: IndexHost) {
        self.handle.shared.send(Input::IndexHost(host));
    }

    pub fn index_status(&self) -> IndexStatus {
        self.handle.index.status()
    }

    /// Which kinds of files have a thumbnail. Before this call all of them have one.
    pub fn set_thumb_kinds(&self, kinds: ThumbKinds) {
        self.handle.shared.send(Input::ThumbKinds(kinds));
    }

    /// What is inside a folder, once it has been counted. Asking starts the work, and
    /// [`Event::DetailsReady`] for `set` says that something is there. A later question counts
    /// again, and gives the old answer until then.
    pub fn folder_facts(&self, set: SetId, folder: &Location) -> Option<FolderFacts> {
        self.handle.facts.ask(set, folder, &self.handle.shared)
    }

    /// The folders inside a folder in natural order, without the hidden ones. `folder` is a path or
    /// an address. Waits for the disk or the server, so it does not belong on the interface thread.
    pub fn folders_in(&self, folder: &Path, cancel: &Cancel) -> Result<Vec<PathBuf>, VfsError> {
        self.entries_in(folder, FolderView::default(), usize::MAX, cancel, |kind| {
            kind == MediaKind::Folder
        })
    }

    /// The first file inside a folder that the viewer shows, in natural order. Waits like
    /// [`Self::folders_in`].
    pub fn first_file_in(
        &self,
        folder: &Path,
        cancel: &Cancel,
    ) -> Result<Option<PathBuf>, VfsError> {
        let view = FolderView {
            media_only: true,
            ..FolderView::default()
        };
        let is_file = |kind| kind != MediaKind::Folder;
        Ok(self.entries_in(folder, view, 1, cancel, is_file)?.pop())
    }

    fn entries_in(
        &self,
        folder: &Path,
        view: FolderView,
        most: usize,
        cancel: &Cancel,
        wanted: impl Fn(MediaKind) -> bool,
    ) -> Result<Vec<PathBuf>, VfsError> {
        let outside = &self.handle.shared.bench.outside;
        let url = folder.to_str().filter(|url| is_remote_url(url));
        let at = match url {
            Some(url) => outside.resolve(url)?,
            None => Location {
                place: PlaceId::LOCAL,
                path: VPath::local(folder.to_owned()),
                member: None,
            },
        };
        let request = ListRequest {
            set: SetId(0),
            source: ListSource::Folder(at),
            view,
            known: None,
            visible: OnScreen::default(),
        };
        let mut last = None;
        outside.list(&request, cancel, &mut |set| last = Some(set))?;
        let Some(set) = last else {
            return Ok(Vec::new());
        };
        let slots = set.order.iter().filter(|slot| {
            let row = set.store.row(**slot);
            row.is_some_and(|row| wanted(row.kind))
        });
        let paths = slots.take(most).filter_map(|slot| {
            let at = set.store.location(*slot)?;
            match at.path.as_local() {
                Some(path) => Some(path.to_owned()),
                None => Some(self.servers().url(&at)?.into()),
            }
        });
        Ok(paths.collect())
    }

    /// A small picture of a file for a dialog, as `Rgba8`. `None` when no decoder reads it. Waits for
    /// the disk and decodes, so it does not belong on the interface thread.
    pub fn small_picture(&self, file: &Location, edge: u32) -> Option<Arc<PixelBuf>> {
        let (cancel, limits) = (Cancel::default(), Limits::for_thumbnail());
        let outside = &self.handle.shared.bench.outside;
        let source = outside.open(file, limits.max_input_bytes, &cancel).ok()?;
        let name = file.path.to_string_lossy();
        let ctx = DecodeCtx::new(&cancel, &limits);
        let reader = &mut *fm_decode::open(&source, Some(&name), &ctx).ok()?.reader;
        let thumb = match fm_decode::embedded_thumb(reader, edge, edge, &ctx) {
            Ok(Some(thumb)) => thumb,
            _ => fm_decode::decode_thumb(reader, edge, &ctx).ok()?,
        };
        Some(thumb.pixels)
    }

    /// Reads the frames of an animated picture on a thread of its own, which ends when the result is
    /// dropped. A picture that is larger than `max_side` has no frames. `wake` is called when a
    /// frame has arrived that somebody waits for.
    pub fn animate(&self, location: Location, max_side: u32, wake: Wake) -> Animation {
        let outside = Arc::clone(&self.handle.shared.bench.outside);
        let name = location.path.to_string_lossy().into_owned();
        let open =
            move |max_bytes, cancel: &Cancel| Ok(outside.open(&location, max_bytes, cancel)?);
        Animation::start(name, open, max_side, wake)
    }

    /// The picture of a file for other programs. `page` counts from 0.
    pub fn original(&self, location: Location, page: u32) -> Original {
        let outside = Arc::clone(&self.handle.shared.bench.outside);
        Original::new(outside, location, page)
    }

    /// This program has written a file. Its folder is listed again at once.
    pub fn file_saved(&self, file: &Location) {
        let folder = file.path.as_local().and_then(Path::parent);
        let Some(folder) = folder else { return };
        let folder = Location {
            place: PlaceId::LOCAL,
            path: VPath::local(folder.to_owned()),
            member: None,
        };
        let shared = &self.handle.shared;
        shared.send(Input::OwnFiles(vec![file.clone()]));
        shared.send(Input::FoldersChanged(vec![folder]));
    }

    /// Appends all waiting events to `out`. The interface calls it once at the start of a frame.
    pub fn drain(&self, out: &mut Vec<Event>) {
        self.handle.shared.drain(out);
    }

    /// Cancels everything and waits for the threads for at most `wait`. Blocks, so it comes after
    /// the last window has closed.
    pub fn shutdown(&self, wait: Duration) {
        // They remove what they have written in part, or go on with a server after the next start.
        self.handle.ops.stop();
        self.handle.shared.stop();
        self.handle.shared.wait_for_end(wait);
        self.handle.remotes.end();
    }

    fn front<T>(&self, read: impl FnOnce(&crate::front::Front) -> T) -> T {
        let front = self.handle.shared.front.lock();
        read(&front.unwrap_or_else(PoisonError::into_inner))
    }
}

/// While a grid is in front. They run behind the interface, so they may use every processor.
fn thumb_threads() -> usize {
    if let Some(workers) = fm_core::trace::workers() {
        return workers;
    }
    if tune::THREADS.is_on() {
        return (tune::THREADS.get() as usize).max(1);
    }
    let logical = thread::available_parallelism().map_or(4, usize::from);
    logical.clamp(2, 16)
}

/// One less than the physical cores. The standard library knows only the logical ones.
fn general_threads() -> usize {
    if let Some(workers) = fm_core::trace::workers() {
        return workers;
    }
    let logical = thread::available_parallelism().map_or(4, usize::from);
    (logical / 2).saturating_sub(1).clamp(2, 6)
}
