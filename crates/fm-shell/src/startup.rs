//! Opens the first file as fast as possible: the decoder, the GPU, the fonts and the window start
//! side by side.

use std::any::Any;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Read};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use fm_canvas::{DVec2, FitMode, ImageCanvas};
use fm_config::{Keys, Paths, Settings, State, WindowGeometry};
use fm_core::{
    ByteSource, Cancel, DecodeCtx, DecodeError, DecodeReq, Decoded, Limits, Location, Mark,
    MediaKind, MemorySource, PlaceId, Quality, SNIFF_LEN, Size, SourceKey, SurfaceKey,
    SurfaceStage, TextureAlpha, TextureClass, TextureDesc, Timeline, UploadError, UploadFormat,
    UploadLease, Uploader, VPath, Version, VfsError, VfsErrorKind, sniff,
};
use fm_engine::{Engine, EngineConfig, Memory};
use fm_gpu::{
    DeviceLost, DisplayTransform, FirstFrame, FirstPipeline, GpuContext, GpuOptions, GpuPreference,
    PictureAlpha, PictureData, PictureDraw, PictureError, PictureFormat, PictureTexture, PoolHooks,
    Rect, SDR_FORMAT, Sampling, ShaderLibrary, Software, Strip, TexturePool, wgpu,
};
use fm_platform::PlatformEvent;
use fm_scene::{Compositor, Filter, MediaQuad, SurfaceFrame, SurfaceStore, ThumbPainter};
use fm_ui::Theme;
use fm_ui::theme::{FontStage, install_fonts};
use winit::window::WindowId;

use crate::args::remote_url;
use crate::event_loop::{Shell, ShellError, Waker};
use crate::host::{self, Renderers};
use crate::input::Keymap;
use crate::open::OpenRequest;
use crate::present::Presented;
use crate::reload::Reload;
use crate::viewer::{fit_view, strip_height};
use crate::window::SIZE;

/// How long the program waits for a driver that still loads when the last window is closed.
const LEAVE_AFTER: Duration = Duration::from_secs(1);
/// Longer than any event loop takes to start.
const LOOP_STARTS: Duration = Duration::from_secs(10);

/// Every GPU that we support has textures of this size.
const MAX_SIDE: u32 = 8192;

/// A problem that ends the program.
pub type FatalError = Box<dyn std::error::Error + Send + Sync>;

/// Shows the first file of the command line.
///
/// Create it before the [`Shell`], since [`Startup::new`] already starts to decode. The first frame
/// uses the one pipeline of [`FirstPipeline`]. Afterwards the picture is a texture of the pool that
/// the compositor draws, like every other picture.
pub struct Startup {
    pub(crate) mailbox: Arc<Mailbox>,
    pub(crate) engine: Engine,
    /// All files of the command line. The engine gets them after the first picture.
    pub(crate) files: Vec<PathBuf>,
    pub(crate) title: String,
    /// The only path is a folder, which has no first picture.
    pub(crate) is_folder: bool,
    /// Where the settings are, instead of the usual place.
    data_dir: Option<PathBuf>,
    /// A file that does not open ends the program instead of leaving an empty window.
    must_open: bool,
    /// Better pictures than `picture` are on their way.
    decoding: bool,
    picture: Option<Picture>,
    /// The texture that the compositor draws, and how it is placed.
    drawn: Option<(SurfaceFrame, Placed)>,
    cancel: Cancel,
    /// Stops a decode whose size nobody wants any more.
    detail: Cancel,
    /// Asks the decoder for a picture that fits a larger window.
    sizes: Option<Sender<Wanted>>,
    asked: Size,
    jobs: Option<Sender<Job>>,
    options: GpuOptions,
    /// No file was named, so the interface is the first thing to see.
    is_plain: bool,
    /// Only OpenGL on Wayland needs it, so the slowest step does not wait for the event loop.
    display: Arc<LateDisplay>,
    gpu_thread: Option<JoinHandle<()>>,
    /// Gets each device.
    #[cfg(feature = "model3d")]
    thumbs: Arc<crate::media_thumbs::Maker>,
}

/// The display connection of the event loop, for the GPU thread that runs before there is one.
#[derive(Default)]
struct LateDisplay(Mutex<Option<fm_gpu::Display>>, Condvar);

impl LateDisplay {
    fn set(&self, display: fm_gpu::Display) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(display);
        self.1.notify_all();
    }

    /// `None` when the event loop does not start.
    fn wait(&self) -> Option<fm_gpu::Display> {
        let display = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let waited = self
            .1
            .wait_timeout_while(display, LOOP_STARTS, |display| display.is_none());
        waited.unwrap_or_else(PoisonError::into_inner).0.clone()
    }
}

/// The device with everything that lives as long as it.
pub(crate) struct Gpu {
    pub context: GpuContext,
    pub pipeline: FirstPipeline,
    /// With the shaders of every crate.
    pub shaders: ShaderLibrary,
    /// `None` until the first picture is on its way to the screen.
    pub pool: Option<Arc<TexturePool>>,
}

/// A decoded picture on the GPU.
pub(crate) struct Picture {
    /// Of the device that holds the texture.
    pub generation: u64,
    texture: PictureTexture,
    key: SurfaceKey,
    placed: Placed,
    quality: Quality,
}

/// Pixels in the layout of their texture.
#[derive(Clone)]
struct Prepared {
    rows: Arc<[u8]>,
    /// As stored.
    size: Size,
    format: UploadFormat,
    alpha: TextureAlpha,
    to_working: [[f32; 3]; 3],
    placed: Placed,
    quality: Quality,
}

impl Prepared {
    fn row_bytes(&self) -> usize {
        self.format.row_bytes(self.size.width) as usize
    }
}

/// Where a picture belongs, apart from its pixels.
#[derive(Clone, Copy, Debug)]
struct Placed {
    orientation: fm_core::Orientation,
    full_size: Size,
    /// Size of the pixels after the orientation is applied.
    shown: Size,
}

struct Wanted {
    size: Size,
    cancel: Cancel,
}

/// What the decoder gives out.
struct Loaded {
    image: Prepared,
    /// The file ends too early or has errors, and a part of the picture is missing.
    damaged: bool,
}

/// Work for the GPU thread.
enum Job {
    Picture(Prepared),
    /// Nothing needs the first picture any more, or there is none.
    Forget,
    /// The device is lost. It opens another one and uploads the last picture again.
    Reopen(Software),
    /// The window needs the device of another adapter.
    Adopt(GpuContext),
}

pub(crate) enum Message {
    Picture(Box<Picture>),
    Damaged,
    Failed(FatalError),
    /// The path of the command line is a folder.
    Folder,
    Config(Box<Config>),
    /// The file of the settings was changed by another program, or could not be written. With what
    /// is wrong. The settings themselves are in [`Reload`].
    Settings(Vec<String>),
    /// Another program has changed `keys.toml`. With what is wrong in it.
    Keys(Keys, Vec<String>),
    /// Another thread has changed what the interface of a window shows.
    Repaint(WindowId),
    Gpu(Result<Box<Gpu>, FatalError>),
    /// With the generation of its device.
    Pool(Arc<TexturePool>, u64),
    Lost(DeviceLost),
    /// The context of the first window, with fonts.
    Fonts(egui::Context),
    /// The later pipelines of one window.
    Layers(WindowId, Box<Layers>),
    /// Those of a start without a picture. `None` when they cannot be made without the window.
    EarlyLayers(Option<Box<Layers>>),
    /// It uses the driver, so the program waits for it at the end.
    Thread(JoinHandle<()>),
    LayersFailed(FatalError),
    /// Events of the engine wait.
    Engine,
    /// Pixels wait for a copy into their texture.
    Upload,
    Platform(PlatformEvent),
    /// The second value says that the only path is a folder.
    Open(OpenRequest, bool),
}

impl Message {
    /// For the report of slow steps.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Picture(_) => "picture",
            Self::Damaged | Self::Failed(_) => "failure",
            Self::Folder => "folder",
            Self::Config(_) => "config",
            Self::Settings(_) => "settings",
            Self::Keys(..) => "keys",
            Self::Repaint(_) => "repaint",
            Self::Gpu(_) => "gpu",
            Self::Pool(..) => "pool",
            Self::Lost(_) => "lost device",
            Self::Fonts(_) => "fonts",
            Self::Layers(..) | Self::EarlyLayers(_) | Self::LayersFailed(_) => "layers",
            Self::Thread(_) => "thread",
            Self::Engine => "engine",
            Self::Upload => "upload",
            Self::Platform(_) => "platform",
            Self::Open(..) => "open",
        }
    }
}

/// What the user has set, read beside the first picture.
pub(crate) struct Config {
    pub settings: Settings,
    pub keymap: Arc<Keymap>,
    /// What is wrong with the files.
    pub problems: Vec<String>,
    pub reload: Arc<Reload>,
    /// Where a start without a file begins.
    pub first_folder: Option<PathBuf>,
    /// For `Engine::set_thumb_folder`.
    pub thumbs: PathBuf,
    /// Bytes that it may take.
    pub thumbs_limit: u64,
}

impl Config {
    fn load(data_dir: Option<PathBuf>, is_plain: bool) -> Self {
        let paths = Paths::resolve(data_dir);
        let reload = Arc::new(Reload::new(&paths));
        let (settings, mut problems) = reload.read();
        for problem in &problems {
            tracing::warn!(problem, "settings");
        }
        crate::settings::tune(&settings);
        crate::keep::load(&paths);
        let first_folder = is_plain
            .then(|| crate::browser::at_start(&settings))
            .flatten();
        // The palette opens within a frame when its list is there.
        if let Err(error) = spawn("index", crate::palette::warm_up) {
            tracing::warn!(%error, "the list of commands is made later");
        }
        let (keys, wrong) = reload.read_keys();
        problems.extend(wrong);
        let (keymap, wrong) = Keymap::with_user(&keys);
        for problem in wrong {
            tracing::warn!(?problem, "keys.toml");
        }
        let thumbs = settings.cache_folder(&paths).join("thumbs");
        let config = Self {
            keymap: Arc::new(keymap),
            problems,
            reload,
            first_folder,
            thumbs_limit: crate::ahead::limit(&settings, &thumbs),
            thumbs,
            settings,
        };
        Timeline::global().mark(Mark::ConfigReady);
        config
    }
}

/// What a window needs from the second frame on.
pub(crate) struct Layers {
    pub compositor: Compositor,
    pub renderers: Renderers,
    pub canvas: ImageCanvas,
    pub thumbs: ThumbPainter,
    /// For a window that has none.
    pub ctx: Option<egui::Context>,
    /// Of the surface that they draw into.
    pub format: wgpu::TextureFormat,
    pub generation: u64,
}

/// Messages to the event loop. They may be sent before the loop exists.
#[derive(Default)]
pub(crate) struct Mailbox(Mutex<Inbox>);

#[derive(Default)]
struct Inbox {
    messages: Vec<Message>,
    /// The loop knows that pictures wait for the next frame.
    knows_uploads: bool,
    /// The first frame that is final has been presented.
    is_started: bool,
    waker: Option<Waker>,
}

impl Mailbox {
    pub fn send(&self, message: Message) {
        let mut inbox = self.lock();
        if matches!(message, Message::Upload) && std::mem::replace(&mut inbox.knows_uploads, true) {
            return;
        }
        inbox.messages.push(message);
        if let Some(waker) = &inbox.waker {
            waker.wake();
        }
    }

    /// Before the uploads are recorded. What comes after that has to wake the loop again.
    pub fn records_uploads(&self) {
        self.lock().knows_uploads = false;
    }

    /// The first window shows what it can of its file, which may be a message.
    pub fn started(&self) {
        self.lock().is_started = true;
    }

    pub fn is_started(&self) -> bool {
        self.lock().is_started
    }

    pub fn take(&self) -> Vec<Message> {
        std::mem::take(&mut self.lock().messages)
    }

    fn lock(&self) -> MutexGuard<'_, Inbox> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What has to be known before the device is opened.
#[derive(Default)]
struct First {
    preference: GpuPreference,
    backend: Option<wgpu::Backend>,
    /// Its place, and whether it filled the screen.
    window: (Option<WindowGeometry>, bool),
}

static FIRST: OnceLock<First> = OnceLock::new();

/// Reads the settings that count from the first moment on, before [`Startup::new`]. Returns
/// whether files go to a process that runs already.
pub fn read_first(data_dir: Option<PathBuf>) -> bool {
    let paths = Paths::resolve(data_dir);
    let (settings, _) = Settings::load(&paths);
    crate::settings::tune(&settings);
    #[cfg(feature = "video")]
    {
        let libmpv = settings.text("advanced.libmpv");
        fm_engine::use_libmpv(libmpv.clone());
        fm_video::use_library(libmpv.into());
    }
    let first = First {
        preference: match settings.text("performance.gpu").as_str() {
            "low_power" => GpuPreference::PowerSaving,
            "fastest" => GpuPreference::HighPerformance,
            _ => GpuPreference::Automatic,
        },
        backend: match settings.text("advanced.gpu_backend").as_str() {
            "dx12" => Some(wgpu::Backend::Dx12),
            "vulkan" => Some(wgpu::Backend::Vulkan),
            "metal" => Some(wgpu::Backend::Metal),
            "gl" => Some(wgpu::Backend::Gl),
            _ => None,
        },
        window: if settings.is_on("general.remember_windows") {
            State::last_window(&paths)
        } else {
            Default::default()
        },
    };
    // Only the first call counts.
    let _ = FIRST.set(first);
    settings.is_on("general.single_instance")
}

/// Lets the device take the shaders that an earlier start has compiled. Before [`Startup::new`].
pub fn keep_shaders(data_dir: Option<PathBuf>) {
    fm_gpu::keep_shaders(Paths::resolve(data_dir).cache);
}

/// Where the last window of the run before was.
pub(crate) fn last_window() -> Option<WindowGeometry> {
    FIRST.get()?.window.0
}

/// Whether it filled the screen at its end.
pub(crate) fn was_full_screen() -> bool {
    FIRST.get().is_some_and(|first| first.window.1)
}

impl Startup {
    /// Starts to read and decode the first of `files`.
    pub fn new(files: Vec<PathBuf>, must_open: bool) -> Result<Self, ShellError> {
        Self::delayed(files, must_open, Duration::ZERO)
    }

    /// For tests: the decoder begins after `delay`.
    #[doc(hidden)]
    pub fn delayed(
        files: Vec<PathBuf>,
        must_open: bool,
        delay: Duration,
    ) -> Result<Self, ShellError> {
        let mailbox = Arc::<Mailbox>::default();
        let title = files.first().map_or_else(String::new, |file| name(file));
        // The window does not exist yet. A wrong guess costs a second decode.
        let size = last_window().map_or(SIZE, |last| last.size.into());
        let expected = size.to_physical(fm_platform::expected_scale());
        let strip = strip_height(fm_platform::expected_scale() as f32) as u32;
        let expected = Size::new(expected.width, expected.height - strip);
        let cancel = Cancel::new();
        let detail = cancel.child();
        let (sizes, requests) = channel();
        let (jobs, work) = channel();
        // The engine opens what is on a server.
        let local = files.first().filter(|file| remote_url(file).is_none());
        let decoding = local.is_some();
        if !decoding {
            // The engine waits for the pool, and nothing comes before it.
            let _ = jobs.send(Job::Forget);
        }
        let is_plain = files.is_empty() && !must_open;
        if let Some(file) = local.cloned() {
            let mailbox = mailbox.clone();
            let jobs = jobs.clone();
            let first = Wanted {
                size: expected,
                cancel: detail.clone(),
            };
            spawn("decode", move || {
                thread::sleep(delay);
                let send = |loaded: Loaded| {
                    // Fails when the window is gone.
                    let _ = jobs.send(Job::Picture(loaded.image));
                    if loaded.damaged {
                        mailbox.send(Message::Damaged);
                    }
                };
                let decoded =
                    catch_unwind(AssertUnwindSafe(|| decode(&file, first, &requests, send)));
                if let Err(error) = decoded.unwrap_or(Err(DecodeError::Crashed)) {
                    if !must_open
                        && let DecodeError::Source(error) = &error
                        && error.kind == VfsErrorKind::IsAFolder
                    {
                        mailbox.send(Message::Folder);
                        return;
                    }
                    mailbox.send(Message::Failed(describe(&error).into()));
                }
            })?;
        }
        fm_core::set_volumes(fm_platform::volume_of);
        let engine = {
            let mailbox = mailbox.clone();
            let config = EngineConfig {
                canvas: expected,
                cache_bytes: None,
            };
            Engine::start(config, Arc::new(move || mailbox.send(Message::Engine)))
        };
        #[cfg(any(feature = "video", feature = "model3d"))]
        let thumbs = Arc::new(crate::media_thumbs::Maker::default());
        #[cfg(any(feature = "video", feature = "model3d"))]
        engine.set_media_thumbs(thumbs.clone());
        engine.set_thumb_priority(fm_platform::step_back);
        engine.set_unplugs(fm_platform::can_be_unplugged);
        engine.set_index_host(crate::ahead::HOST);
        // On Linux the engine knows by itself.
        if cfg!(any(windows, target_os = "macos")) {
            engine.set_memory_probe(Arc::new(|| {
                let status = fm_platform::memory_status()?;
                Some(Memory {
                    total: status.total,
                    available: status.available,
                })
            }));
        }
        let display = Arc::<LateDisplay>::default();
        let options = {
            let mailbox = mailbox.clone();
            let display = Arc::clone(&display);
            let first = FIRST.get_or_init(First::default);
            GpuOptions {
                preference: first.preference,
                first_backend: first.backend,
                display: Some(Arc::new(move || display.wait())),
                on_lost: Some(Arc::new(move |lost| mailbox.send(Message::Lost(lost)))),
                ..Default::default()
            }
        };
        let mut startup = Self {
            mailbox,
            engine,
            decoding,
            files,
            title,
            is_folder: false,
            data_dir: None,
            must_open,
            picture: None,
            drawn: None,
            cancel,
            detail,
            sizes: Some(sizes),
            asked: expected,
            jobs: Some(jobs),
            options,
            is_plain,
            display,
            gpu_thread: None,
            #[cfg(feature = "model3d")]
            thumbs,
        };
        startup.open_gpu(work)?;
        let mailbox = startup.mailbox.clone();
        spawn("fonts", move || {
            let ctx = host::prepare(&Theme::new(Default::default()));
            if is_plain {
                // No frame comes before the interface.
                install_fonts(&ctx, FontStage::Bundled);
                host::warm_up(&ctx);
            }
            mailbox.send(Message::Fonts(ctx));
        })?;
        Ok(startup)
    }

    /// The folder of `--data-dir`.
    pub fn set_data_dir(&mut self, folder: Option<PathBuf>) {
        self.engine.set_data_dir(folder.clone());
        crate::places::connect(&self.engine);
        self.data_dir = folder;
    }

    /// Connects the results of the threads to the event loop of `shell`.
    pub(crate) fn connect(&mut self, shell: &Shell) -> Result<(), ShellError> {
        self.mailbox.lock().waker = Some(shell.waker());
        self.display.set(Arc::new(shell.display()));
        let (mailbox, data_dir) = (self.mailbox.clone(), self.data_dir.take());
        let is_plain = self.is_plain;
        spawn("config", move || {
            mailbox.send(Message::Config(Box::new(Config::load(data_dir, is_plain))));
        })?;
        Ok(())
    }

    fn open_gpu(&mut self, work: Receiver<Job>) -> Result<(), ShellError> {
        let worker = GpuWorker {
            mailbox: self.mailbox.clone(),
            engine: self.engine.clone(),
            options: self.options.clone(),
            cancel: self.cancel.clone(),
            layers_first: self.is_plain,
            latest: None,
            forgotten: false,
            #[cfg(feature = "model3d")]
            thumbs: Arc::clone(&self.thumbs),
        };
        self.gpu_thread = Some(spawn("gpu", move || worker.run(&work))?);
        Ok(())
    }

    /// Every object of the lost device has to be gone. Opens the next one on the GPU thread.
    pub(crate) fn device_lost(&mut self, software: Software) {
        self.forget_picture();
        #[cfg(feature = "model3d")]
        self.thumbs.set_gpu(None);
        if let Some(jobs) = &self.jobs {
            // The thread ends only together with this value.
            let _ = jobs.send(Job::Reopen(software));
        }
    }

    /// The device cannot draw into `window`. Opens one that can and goes on with it. Everything
    /// that was made with `old` has to be gone.
    pub(crate) fn adopt(
        &mut self,
        old: &GpuContext,
        window: Arc<winit::window::Window>,
    ) -> Result<(), FatalError> {
        let gpu = old.reopen_for(&self.options, window)?;
        self.forget_picture();
        #[cfg(feature = "model3d")]
        self.thumbs.set_gpu(None);
        if let Some(jobs) = &self.jobs {
            let _ = jobs.send(Job::Adopt(gpu));
        }
        Ok(())
    }

    /// The next device gets the picture again, unless there never was one.
    fn forget_picture(&mut self) {
        if self.picture.take().is_some() {
            self.decoding = true;
        }
        self.drawn = None;
    }

    /// The picture is complete, or there will be none.
    pub(crate) fn progress(&self) -> Presented {
        match (&self.picture, self.decoding) {
            (_, false) => Presented::Picture,
            (Some(_), true) => Presented::Preview,
            (None, true) => Presented::Canvas,
        }
    }

    pub(crate) fn picture(&mut self, picture: Picture) {
        self.decoding = picture.quality < Quality::Fit;
        self.picture = Some(picture);
    }

    pub(crate) fn damaged(&mut self) {
        let text = format!(
            "{}: the file is damaged, a part of the picture is missing",
            self.title
        );
        report(&text);
    }

    /// The engine lists the folder instead.
    pub(crate) fn folder(&mut self) {
        self.is_folder = true;
        self.decoding = false;
    }

    /// The device is there without a first picture, or the viewer has a better one.
    pub(crate) fn forget(&mut self) {
        self.picture = None;
        self.drawn = None;
        self.decoding = false;
        self.detail.cancel();
        self.sizes = None;
        if let Some(jobs) = &self.jobs {
            let _ = jobs.send(Job::Forget);
        }
    }

    /// An error when the program must end.
    pub(crate) fn failed(&mut self, error: FatalError) -> Result<(), FatalError> {
        if !self.decoding {
            tracing::warn!(%error, "no sharper picture");
            return Ok(());
        }
        self.decoding = false;
        let text = format!("{}: {error}", self.title);
        if self.must_open {
            return Err(text.into());
        }
        report(&text);
        Ok(())
    }

    /// Draws and submits the frame before the layers of the window exist.
    pub(crate) fn draw_first(
        &self,
        gpu: &Gpu,
        view: &wgpu::TextureView,
        size: [u32; 2],
        display: &DisplayTransform,
        canvas: [u8; 3],
        place: Option<(Rect, FitMode)>,
    ) {
        let picture = place.zip(self.picture.as_ref());
        let strip = place
            .map(|(region, _)| region.y)
            .filter(|height| *height > 0.0);
        let frame = FirstFrame {
            canvas,
            strip: strip.map(|height| Strip {
                height,
                color: canvas,
            }),
            picture: picture.map(|((region, fit), picture)| {
                let dst = placed(picture.placed.full_size, region, fit);
                draw(&picture.texture, &picture.placed, dst)
            }),
        };
        gpu.pipeline
            .render(&gpu.context, view, size, display, &frame);
    }

    /// No file was named, and the program does not end after the first frame.
    pub(crate) fn is_plain(&self) -> bool {
        self.is_plain
    }

    pub(crate) fn has_picture(&self) -> bool {
        self.picture.is_some()
    }

    /// Whether the compositor can take over without losing the picture.
    pub(crate) fn is_pooled(&mut self, textures: &dyn SurfaceStore) -> bool {
        let Some(picture) = &self.picture else {
            return true;
        };
        if let Some(frame) = textures.frame(&picture.key) {
            self.drawn = Some((frame, picture.placed));
        }
        self.drawn.is_some()
    }

    /// The picture for the compositor.
    pub(crate) fn quad(&self, region: Rect, fit: FitMode) -> Option<MediaQuad> {
        let (frame, about) = self.drawn.as_ref()?;
        Some(quad(frame, about, placed(about.full_size, region, fit)))
    }

    /// Asks for more pixels when the window shows the picture larger than it was decoded.
    pub(crate) fn ask_for_detail(&mut self, region: Rect) {
        let size = Size::new(region.width as u32, region.height as u32);
        let Some(picture) = &self.picture else { return };
        if picture.quality != Quality::Fit || size == self.asked {
            return;
        }
        let have = picture.placed.shown;
        let dst = region.fit([
            picture.placed.full_size.width,
            picture.placed.full_size.height,
        ]);
        // The fitted size is rounded, so one pixel is no loss.
        if dst.width > have.width as f32 + 1.0 || dst.height > have.height as f32 + 1.0 {
            self.asked = size;
            self.detail.cancel();
            self.detail = self.cancel.child();
            let cancel = self.detail.clone();
            if let Some(sizes) = &self.sizes {
                // The decoder has ended after a failure.
                let _ = sizes.send(Wanted { size, cancel });
            }
        }
    }
}

impl Drop for Startup {
    /// Leaving `main` while a driver is still loading can crash the process, but a driver that
    /// hangs must not keep it.
    fn drop(&mut self) {
        self.cancel.cancel();
        // The decoder waits for sizes and the GPU thread for pictures.
        self.sizes = None;
        self.jobs = None;
        if let Some(thread) = self.gpu_thread.take() {
            leave(thread);
        }
    }
}

/// Waits a while for a thread that uses the driver.
pub(crate) fn leave(thread: JoinHandle<()>) {
    let begun = Instant::now();
    while !thread.is_finished() {
        if begun.elapsed() > LEAVE_AFTER {
            tracing::warn!("a thread does not end");
            return;
        }
        thread::sleep(Duration::from_millis(2));
    }
    let _: Result<(), Box<dyn Any + Send>> = thread.join();
}

/// Opens the device and copies pictures to it, so that the event loop never waits for either.
struct GpuWorker {
    mailbox: Arc<Mailbox>,
    engine: Engine,
    options: GpuOptions,
    cancel: Cancel,
    /// No picture comes before the interface.
    layers_first: bool,
    /// For the upload to the next device.
    latest: Option<Prepared>,
    /// The pool does not wait for a picture any more.
    forgotten: bool,
    #[cfg(feature = "model3d")]
    thumbs: Arc<crate::media_thumbs::Maker>,
}

impl GpuWorker {
    fn run(mut self, work: &Receiver<Job>) {
        let mut opened = self.guarded(|worker| Ok(GpuContext::open(&worker.options)?));
        loop {
            // Without an answer the window would stay empty for ever.
            let context = match opened.and_then(|gpu| self.guarded(|worker| worker.ready(gpu))) {
                Ok(context) => context,
                Err(error) => {
                    self.mailbox.send(Message::Gpu(Err(error)));
                    return;
                }
            };
            let mut pool = None;
            if let Some(image) = self.latest.clone() {
                self.show(&context, &mut pool, &image);
            } else if self.forgotten {
                self.make_pool(&context, &mut pool);
            }
            opened = loop {
                match work.recv() {
                    Ok(Job::Picture(image)) => {
                        self.show(&context, &mut pool, &image);
                        self.latest = Some(image);
                    }
                    Ok(Job::Forget) => {
                        self.latest = None;
                        self.forgotten = true;
                        self.make_pool(&context, &mut pool);
                    }
                    Ok(Job::Reopen(software)) => {
                        self.options.software = software;
                        break self.guarded(|worker| Ok(context.reopen(&worker.options)?));
                    }
                    Ok(Job::Adopt(context)) => break Ok(context),
                    Err(_) => return,
                }
            };
        }
    }

    fn guarded<T>(
        &self,
        run: impl FnOnce(&Self) -> Result<T, FatalError>,
    ) -> Result<T, FatalError> {
        let result = catch_unwind(AssertUnwindSafe(|| run(self)));
        result.unwrap_or_else(|_| Err("the GPU driver crashed".into()))
    }

    /// Builds the first pipeline and hands the device to the event loop.
    fn ready(&self, context: GpuContext) -> Result<GpuContext, FatalError> {
        Timeline::global().mark(Mark::DeviceReady);
        let mut shaders = ShaderLibrary::new();
        fm_scene::add_shaders(&mut shaders);
        fm_canvas::add_shaders(&mut shaders);
        if self.layers_first && context.generation == 0 {
            self.build_early(&context, &shaders)?;
        }
        let pipeline = FirstPipeline::new(&context, &shaders, SDR_FORMAT)?;
        Timeline::global().mark(Mark::PipelineReady);
        #[cfg(feature = "model3d")]
        self.thumbs.set_gpu(Some(context.clone()));
        self.mailbox.send(Message::Gpu(Ok(Box::new(Gpu {
            context: context.clone(),
            pipeline,
            shaders,
            pool: None,
        }))));
        Ok(context)
    }

    /// Starts the pipelines of the interface before the window has a surface, with the format that
    /// nearly every one has.
    fn build_early(&self, gpu: &GpuContext, shaders: &ShaderLibrary) -> Result<(), FatalError> {
        let (gpu, shaders) = (gpu.clone(), shaders.clone());
        let mailbox = self.mailbox.clone();
        let thread = spawn("layers", move || {
            let made = make_layers(&gpu, &shaders, SDR_FORMAT, || None);
            if let Err(error) = &made {
                tracing::warn!(%error, "the interface waits for the window");
            }
            mailbox.send(Message::EarlyLayers(made.ok().map(Box::new)));
        })?;
        self.mailbox.send(Message::Thread(thread));
        Ok(())
    }

    fn show(&self, gpu: &GpuContext, pool: &mut Option<Arc<TexturePool>>, image: &Prepared) {
        let shown = self.guarded(|worker| {
            let key = key(image.quality, image.size, gpu.generation);
            worker.mailbox.send(Message::Picture(Box::new(Picture {
                generation: gpu.generation,
                texture: upload(gpu, image)?,
                key,
                placed: image.placed,
                quality: image.quality,
            })));
            let pool = worker.make_pool(gpu, pool);
            if let Err(error) = to_pool(&*pool, key, image, &worker.cancel) {
                // The first texture stays in use.
                tracing::warn!(%error, "the picture did not get into the pool");
            }
            Ok(())
        });
        // The upload to a lost device fails, and the picture comes again with the next one.
        if let Err(error) = shown
            && !gpu.is_lost()
        {
            self.mailbox.send(Message::Failed(error));
        }
    }

    fn make_pool(&self, gpu: &GpuContext, pool: &mut Option<Arc<TexturePool>>) -> Arc<TexturePool> {
        let make = || {
            let pool = self.pool(gpu);
            let message = Message::Pool(pool.clone(), gpu.generation);
            self.mailbox.send(message);
            pool
        };
        Arc::clone(pool.get_or_insert_with(make))
    }

    fn pool(&self, gpu: &GpuContext) -> Arc<TexturePool> {
        let mailbox = self.mailbox.clone();
        let engine = self.engine.clone();
        TexturePool::new(
            gpu,
            PoolHooks {
                wake: Arc::new(move || mailbox.send(Message::Upload)),
                evicted: Arc::new(move |keys| engine.texture_evicted(keys)),
            },
        )
    }
}

/// Builds the later pipelines of a window beside the event loop. `ctx` is `None` for a window that
/// has an interface, and the inner value may be a context with fonts that is ready.
pub(crate) fn build_layers(
    mailbox: Arc<Mailbox>,
    window: WindowId,
    gpu: &Gpu,
    format: wgpu::TextureFormat,
    ctx: Option<Option<egui::Context>>,
    theme: Theme,
) -> Result<JoinHandle<()>, ShellError> {
    let context = gpu.context.clone();
    let shaders = gpu.shaders.clone();
    spawn("layers", move || {
        let fonts = || {
            ctx.map(|ctx| {
                let ctx = ctx.unwrap_or_else(|| host::prepare(&theme));
                // The first frame needed none of the icons.
                install_fonts(&ctx, FontStage::All);
                host::warm_up(&ctx);
                ctx
            })
        };
        mailbox.send(match make_layers(&context, &shaders, format, fonts) {
            Ok(layers) => Message::Layers(window, Box::new(layers)),
            Err(error) => Message::LayersFailed(error),
        });
    })
}

/// Compiles the pipelines side by side, since each one costs many milliseconds.
fn make_layers(
    gpu: &GpuContext,
    shaders: &ShaderLibrary,
    format: wgpu::TextureFormat,
    fonts: impl FnOnce() -> Option<egui::Context>,
) -> Result<Layers, FatalError> {
    fm_core::StartupGuard::global().started(fm_core::Subsystem::LaterPipelines);
    let crashed = |_| FatalError::from("the GPU driver crashed");
    let thread = |name: &str| thread::Builder::new().name(name.into()).stack_size(STACK);
    thread::scope(|scope| {
        let compositor =
            thread("compositor").spawn_scoped(scope, || Compositor::new(gpu, shaders, format))?;
        let canvas =
            thread("canvas").spawn_scoped(scope, || ImageCanvas::new(gpu, shaders, format))?;
        let thumbs = thread("thumbs").spawn_scoped(scope, || ThumbPainter::new(gpu, shaders))?;
        let renderers = thread("renderers").spawn_scoped(scope, || Renderers::new(gpu))?;
        let ctx = catch_unwind(AssertUnwindSafe(fonts));
        // All of them end before the first error counts.
        let (compositor, canvas) = (compositor.join(), canvas.join());
        let (thumbs, renderers) = (thumbs.join(), renderers.join());
        Ok(Layers {
            compositor: compositor.map_err(crashed)??,
            canvas: canvas.map_err(crashed)??,
            thumbs: thumbs.map_err(crashed)??,
            renderers: renderers.map_err(crashed)?,
            ctx: ctx.map_err(crashed)?,
            format,
            generation: gpu.generation,
        })
    })
}

/// As for the threads of the engine, since the first picture is decoded here. A decoder that needs
/// more ends the whole program.
const STACK: usize = 8 << 20;

pub(crate) fn spawn(
    name: &str,
    run: impl FnOnce() + Send + 'static,
) -> Result<JoinHandle<()>, ShellError> {
    let thread = thread::Builder::new().name(name.into()).stack_size(STACK);
    let thread = thread.spawn(run);
    thread.map_err(ShellError::Thread)
}

fn report(text: &str) {
    eprintln!("fastmedia: {text}");
}

/// The last part of the path, or all of it for `.` and a drive.
fn name(file: &Path) -> String {
    let name = file.file_name().unwrap_or(file.as_os_str());
    name.to_string_lossy().into_owned()
}

/// Why a file does not open, for the user.
fn describe(error: &DecodeError) -> String {
    match error {
        DecodeError::Source(error) => {
            let text = match error.kind {
                VfsErrorKind::NotFound => "the file does not exist",
                VfsErrorKind::IsAFolder => "this is a folder",
                VfsErrorKind::PermissionDenied => "reading the file is not allowed",
                _ => "the file cannot be read",
            };
            match &error.source {
                Some(source) => format!("{text} ({source})"),
                None => text.into(),
            }
        }
        DecodeError::Unsupported { detail, .. } => {
            format!("FastMedia cannot show this file ({detail})")
        }
        DecodeError::TooLarge { .. } | DecodeError::TooWide { .. } => {
            "the picture is too large".into()
        }
        other => other.to_string(),
    }
}

/// Sends the preview of the file, the picture for a window of the first size, and then one more
/// for each size in `requests` until the file has no more detail.
fn decode(
    path: &Path,
    mut wanted: Wanted,
    requests: &Receiver<Wanted>,
    send: impl Fn(Loaded),
) -> Result<(), DecodeError> {
    let marks = Timeline::global();
    let source: Arc<dyn ByteSource> = Arc::new(read(path, &limits(), &wanted.cancel)?);
    marks.mark(Mark::FileRead);
    let name = path.file_name().and_then(OsStr::to_str);
    // The time for the read does not count, a slow disk is no fault of the file.
    let limits = limits();
    let ctx = DecodeCtx::new(&wanted.cancel, &limits);
    let mut reader = fm_engine::open(&source, name, &ctx)?.reader;
    match reader
        .preview(wanted.size.long_edge(), &ctx)
        .and_then(|preview| preview.map(|image| prepare(&image, &ctx)).transpose())
    {
        Ok(Some(image)) => {
            marks.mark(Mark::PreviewReady);
            send(Loaded {
                image,
                damaged: false,
            });
        }
        Ok(None) => {}
        Err(error) => tracing::warn!(%error, "no preview"),
    }
    loop {
        match decode_fit(reader.as_mut(), &wanted) {
            // A newer size is on its way.
            Err(DecodeError::Cancelled) => {}
            Err(error) => return Err(error),
            Ok(loaded) => {
                // Files without a preview have their first pixels only now.
                marks.mark(Mark::PreviewReady);
                marks.mark(Mark::FitReady);
                let complete = loaded.image.quality == Quality::Full;
                send(loaded);
                if complete {
                    return Ok(());
                }
            }
        }
        // Fails when the window is gone.
        let Ok(next) = requests.recv() else {
            return Ok(());
        };
        wanted = requests.try_iter().last().unwrap_or(next);
    }
}

fn decode_fit(
    reader: &mut dyn fm_core::ImageReader,
    wanted: &Wanted,
) -> Result<Loaded, DecodeError> {
    // Each decode has its own deadline.
    let limits = limits();
    let ctx = DecodeCtx::new(&wanted.cancel, &limits);
    let (image, damaged) = match reader.decode(&DecodeReq::fit(wanted.size), &ctx) {
        Err(DecodeError::Damaged {
            detail,
            partial: Some(image),
        }) => {
            tracing::warn!(%detail, "the file is damaged");
            (*image, true)
        }
        other => (other?, false),
    };
    Ok(Loaded {
        image: prepare(&image, &ctx)?,
        damaged,
    })
}

/// One picture may take a quarter of the free memory.
fn limits() -> Limits {
    let mut limits = Limits::for_open();
    let asked = fm_platform::memory_status().map(|status| status.available);
    let known = || fm_engine::system_memory().map(|memory| memory.available);
    if let Some(memory) = asked.or_else(known) {
        limits.max_output_bytes = limits.max_output_bytes.min(memory / 4);
    }
    limits
}

/// Reads a regular file. A file of another kind is refused after its first bytes.
fn read(path: &Path, limits: &Limits, cancel: &Cancel) -> Result<MemorySource, DecodeError> {
    const STEP: u64 = 1 << 20;
    // Asked before the file is opened: opening a pipe waits for its other end.
    let about = fs::metadata(path)?;
    if about.is_dir() {
        return Err(io::Error::from(io::ErrorKind::IsADirectory).into());
    }
    if !about.is_file() {
        return Err(VfsError {
            source: Some("not a regular file".into()),
            ..VfsErrorKind::Unsupported.into()
        }
        .into());
    }
    limits.check_input(about.len())?;
    let mut file = File::open(path)?;
    let mut bytes = Vec::new();
    file.by_ref()
        .take(SNIFF_LEN as u64)
        .read_to_end(&mut bytes)?;
    let format = sniff(&bytes, path.file_name().and_then(OsStr::to_str)).format;
    if format.kind() != MediaKind::Image {
        return Err(DecodeError::unsupported(
            format,
            "the format is unknown or not a picture",
        ));
    }
    let len = about.len();
    let rest = usize::try_from(len).unwrap_or(usize::MAX);
    bytes
        .try_reserve_exact(rest.saturating_sub(bytes.len()))
        .map_err(|_| fm_core::AllocError { bytes: len })?;
    while file.by_ref().take(STEP).read_to_end(&mut bytes)? > 0 {
        // The file can grow while it is read.
        limits.check_input(bytes.len() as u64)?;
        if cancel.is_cancelled() {
            return Err(DecodeError::Cancelled);
        }
    }
    Ok(MemorySource::new(bytes).with_path(path))
}

/// Converts the pixels for the GPU, as the engine does for every later picture.
fn prepare(image: &Decoded, ctx: &DecodeCtx<'_>) -> Result<Prepared, DecodeError> {
    let mut pixels = Arc::clone(&image.base);
    let mut quality = image.quality;
    let edge = pixels.size().long_edge();
    if edge > MAX_SIDE {
        // Tiles replace this.
        let side = |side: u32| {
            let side = u64::from(side) * u64::from(MAX_SIDE) / u64::from(edge);
            u32::try_from(side).unwrap_or(MAX_SIDE).max(1)
        };
        let size = Size::new(side(pixels.width), side(pixels.height));
        pixels = Arc::new(fm_engine::resize(&pixels, size, ctx)?);
        quality = quality.min(Quality::Fit);
    }
    let converter = fm_engine::Prepared::new(&pixels)?;
    let row_bytes = converter.format.row_bytes(pixels.width);
    let len = row_bytes * u64::from(pixels.height);
    ctx.limits.check_output(len)?;
    let mut rows = Rows::default();
    usize::try_from(len)
        .ok()
        .and_then(|len| rows.0.try_reserve_exact(len).ok())
        .ok_or(fm_core::AllocError { bytes: len })?;
    converter.write(&pixels, &mut rows, ctx.cancel)?;
    Ok(Prepared {
        rows: rows.0.into(),
        size: pixels.size(),
        format: converter.format,
        alpha: converter.alpha,
        to_working: converter.to_working,
        placed: Placed {
            orientation: image.orientation,
            full_size: image.full_size,
            shown: image.orientation.apply(pixels.size()),
        },
        quality,
    })
}

/// Keeps what the converter writes, since two textures get it.
#[derive(Default)]
struct Rows(Vec<u8>);

impl UploadLease for Rows {
    fn write(&mut self, _: u32, rows: &[u8], _: &Cancel) -> Result<(), UploadError> {
        self.0.extend_from_slice(rows);
        Ok(())
    }

    fn finish(self: Box<Self>) -> Result<(), UploadError> {
        Ok(())
    }
}

/// Copies the picture into the texture of the first frame.
fn upload(gpu: &GpuContext, pixels: &Prepared) -> Result<PictureTexture, PictureError> {
    let data = PictureData {
        width: pixels.size.width,
        height: pixels.size.height,
        bytes_per_row: pixels.row_bytes() as u32,
        pixels: &pixels.rows,
        format: match pixels.format {
            UploadFormat::Rgba16Float => PictureFormat::Rgba16Float,
            UploadFormat::Rgba16FloatHdr => PictureFormat::Rgba16FloatHdr,
            _ => PictureFormat::Rgba8Srgb,
        },
        alpha: match pixels.alpha {
            TextureAlpha::Opaque => PictureAlpha::Opaque,
            TextureAlpha::Premultiplied => PictureAlpha::Premultiplied,
        },
        to_working: pixels.to_working,
    };
    PictureTexture::upload(gpu, &data)
}

/// The key of the first picture. The engine makes its own from the file.
fn key(quality: Quality, size: Size, generation: u64) -> SurfaceKey {
    let location = Location {
        place: PlaceId::LOCAL,
        path: VPath::remote(*b"first picture"),
        member: None,
    };
    SurfaceKey {
        source: SourceKey::new(&generation.to_le_bytes(), &location, &Version::default()),
        page: 0,
        stage: match quality {
            Quality::Thumb | Quality::Preview => SurfaceStage::Preview,
            Quality::Fit => SurfaceStage::Fit(size),
            Quality::Full => SurfaceStage::Full,
        },
    }
}

/// Copies the picture into a texture of the pool, which is what the compositor draws.
fn to_pool(
    pool: &dyn Uploader,
    key: SurfaceKey,
    pixels: &Prepared,
    cancel: &Cancel,
) -> Result<(), UploadError> {
    const BAND: u32 = 64;
    let mut lease = pool.begin(&TextureDesc {
        key,
        size: pixels.size,
        format: pixels.format,
        alpha: pixels.alpha,
        to_working: pixels.to_working,
        mips: true,
        class: TextureClass::Pinned,
    })?;
    let bands = pixels.rows.chunks(pixels.row_bytes() * BAND as usize);
    for (first, band) in (0..).step_by(BAND as usize).zip(bands) {
        lease.write(first, band, cancel)?;
    }
    lease.finish()
}

/// Where a picture appears in the area of the picture, whatever its decoded size is. The same place
/// as in the viewer, which takes over soon.
fn placed(full: Size, region: Rect, fit: FitMode) -> Rect {
    if fit == FitMode::Shrink {
        return region.fit([full.width, full.height]);
    }
    let view = fit_view(fit, full, region);
    let start = view.image_to_screen(DVec2::ZERO, full);
    Rect::new(
        start.x.round() as f32,
        start.y.round() as f32,
        (f64::from(full.width) * view.zoom) as f32,
        (f64::from(full.height) * view.zoom) as f32,
    )
}

/// One texel per physical pixel.
fn is_exact(about: &Placed, dst: Rect) -> bool {
    [about.shown.width as f32, about.shown.height as f32] == [dst.width, dst.height]
}

fn quad(frame: &SurfaceFrame, about: &Placed, dst: Rect) -> MediaQuad {
    MediaQuad {
        orient: about.orientation,
        filter: if is_exact(about, dst) {
            Filter::Exact
        } else {
            Filter::Smooth
        },
        ..MediaQuad::new(frame.clone(), dst)
    }
}

fn draw<'a>(texture: &'a PictureTexture, about: &Placed, dst: Rect) -> PictureDraw<'a> {
    PictureDraw {
        orientation: about.orientation.exif(),
        sampling: if is_exact(about, dst) {
            Sampling::Nearest
        } else {
            Sampling::Linear
        },
        ..PictureDraw::new(texture, dst)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use fm_core::{Alpha, Orientation, PixelBuf, PixelFormat};
    use fm_gpu_test::{Limit, assert_reference, headless, render};
    use fm_testkit::corpus_path;

    use super::*;

    fn wanted(size: Size) -> Wanted {
        Wanted {
            size,
            cancel: Cancel::new(),
        }
    }

    fn load(path: &Path, first: Wanted, later: Vec<Wanted>) -> Result<Vec<Loaded>, DecodeError> {
        let (sizes, requests) = channel();
        for size in later {
            sizes.send(size).unwrap();
        }
        drop(sizes);
        let sent = RefCell::new(Vec::new());
        let send = |loaded| sent.borrow_mut().push(loaded);
        decode(path, first, &requests, send)?;
        Ok(sent.into_inner())
    }

    fn pictures(name: &str, first: Size, later: &[Size]) -> Vec<Prepared> {
        let later = later.iter().copied().map(wanted).collect();
        let loaded = load(&corpus_path(name), wanted(first), later).unwrap();
        loaded.into_iter().map(|loaded| loaded.image).collect()
    }

    fn error(path: &Path) -> DecodeError {
        let loaded = load(path, wanted(Size::new(9, 9)), Vec::new());
        loaded.map(|_| ()).unwrap_err()
    }

    fn picture(format: PixelFormat, size: Size, alpha: Alpha, bytes: &[u8]) -> PixelBuf {
        let mut pixels = PixelBuf::new(format, size, alpha).unwrap();
        pixels.bytes_mut().copy_from_slice(bytes);
        pixels
    }

    /// The place below the title strip.
    fn region(size: Size) -> Rect {
        Rect::new(0.0, 32.0, size.width as f32, size.height as f32 - 32.0)
    }

    /// The first frame of a window, drawn without the window.
    fn assert_frame(name: &str, reference: &str, size: Size, limit: Limit) {
        let Some(gpu) = headless() else { return };
        let image = pictures(name, size, &[]).pop().unwrap();
        let texture = upload(&gpu, &image).unwrap();
        let dst = placed(image.placed.full_size, region(size), FitMode::Shrink);
        let pipeline = FirstPipeline::new(&gpu, &ShaderLibrary::new(), SDR_FORMAT).unwrap();
        let frame = FirstFrame {
            canvas: [0x18; 3],
            strip: Some(Strip {
                height: 32.0,
                color: [0x18; 3],
            }),
            picture: Some(draw(&texture, &image.placed, dst)),
        };
        let pixels = [size.width, size.height];
        let actual = render(&gpu, pixels, SDR_FORMAT, |view| {
            pipeline.render(&gpu, view, pixels, &DisplayTransform::SRGB, &frame);
        });
        let folder = env!("CARGO_MANIFEST_DIR");
        assert_reference(&gpu, folder, reference, &actual, limit);
    }

    /// The smoke job compares its screenshot with the same reference.
    #[test]
    fn a_small_picture_is_centred_at_100_percent() {
        assert_frame("a.jpg", "a-1200x800", Size::new(1200, 800), Limit::Steps(3));
    }

    #[test]
    fn a_turned_picture_is_reduced_to_the_window() {
        // FLIP counts rounding by a single step on this gradient as more than its limit.
        assert_frame("b.jpg", "b-300x300", Size::new(300, 300), Limit::Steps(1));
    }

    #[test]
    fn a_preview_comes_first_and_larger_windows_get_more_detail() {
        let quality = |images: &[Prepared]| images.iter().map(|i| i.quality).collect::<Vec<_>>();
        let small = Size::new(120, 160);
        let images = pictures("b.jpg", small, &[]);
        assert_eq!(quality(&images), [Quality::Preview, Quality::Fit]);
        let images = pictures("a.jpg", small, &[Size::new(200, 200), Size::new(640, 480)]);
        assert_eq!(quality(&images), [Quality::Fit, Quality::Full]);
    }

    #[test]
    fn a_missing_file_is_an_error() {
        let error = error(&corpus_path("no.jpg"));
        assert!(matches!(&error, DecodeError::Source(e) if e.kind == VfsErrorKind::NotFound));
        assert!(describe(&error).starts_with("the file does not exist"));
    }

    #[test]
    fn folders_and_other_formats_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let message = describe(&error(dir.path()));
        assert!(message.starts_with("this is a folder"), "{message}");
        let film = dir.path().join("film.webm");
        fs::write(&film, b"\x1a\x45\xdf\xa3 and so on").unwrap();
        assert!(matches!(error(&film), DecodeError::Unsupported { .. }));
    }

    #[test]
    fn a_cut_off_file_is_shown_and_reported() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("cut.jpg");
        let bytes = fs::read(corpus_path("a.jpg")).unwrap();
        fs::write(&file, &bytes[..bytes.len() / 2]).unwrap();
        let loaded = load(&file, wanted(Size::new(640, 480)), Vec::new()).unwrap();
        assert!(loaded.last().unwrap().damaged);
    }

    #[test]
    fn a_cancelled_size_gives_way_to_the_next() {
        let old = wanted(Size::new(200, 200));
        old.cancel.cancel();
        let later = vec![old, wanted(Size::new(640, 480))];
        let loaded = load(&corpus_path("a.jpg"), wanted(Size::new(120, 160)), later).unwrap();
        assert_eq!(loaded.last().unwrap().image.quality, Quality::Full);
    }

    #[test]
    fn the_colours_of_the_file_reach_the_first_frame() {
        let image = |format, alpha, bytes: &[u8]| Decoded {
            base: Arc::new(picture(format, Size::new(1, 1), alpha, bytes)),
            gain_map: None,
            second_eye: None,
            orientation: Orientation::Normal,
            full_size: Size::new(1, 1),
            quality: Quality::Full,
        };
        let limits = Limits::for_open();
        let cancel = Cancel::new();
        let convert = |image: &Decoded, limits: &Limits| {
            prepare(image, &DecodeCtx::new(&cancel, limits)).map(|pixels| pixels.rows.to_vec())
        };
        let gray = image(PixelFormat::Gray8, Alpha::Opaque, &[7]);
        assert_eq!(convert(&gray, &limits).unwrap(), [7, 7, 7, 255]);
        // Multiplied by alpha in linear light.
        let clear = image(PixelFormat::Rgba8, Alpha::Straight, &[255, 0, 255, 128]);
        let row = convert(&clear, &limits).unwrap();
        assert!(row[0].abs_diff(188) <= 1 && row[1] == 0, "{row:?}");
        let tight = Limits {
            max_output_bytes: 3,
            ..limits
        };
        assert!(convert(&gray, &tight).is_err());
    }

    /// The layers take over after the first frame, and the user must not see it.
    #[test]
    fn the_compositor_draws_the_same_as_the_first_pipeline() {
        let Some(gpu) = headless() else { return };
        let size = Size::new(1200, 800);
        let image = pictures("a.jpg", size, &[]).pop().unwrap();
        let hooks = PoolHooks {
            wake: Arc::new(|| {}),
            evicted: Arc::new(|_| {}),
        };
        let pool = TexturePool::new(&gpu, hooks);
        let key = key(image.quality, image.size, gpu.generation);
        to_pool(&*pool, key, &image, &Cancel::new()).unwrap();
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        assert!(!pool.record(&gpu, &mut encoder, u64::MAX));
        gpu.queue.submit([encoder.finish()]);
        pool.submitted(&gpu);

        let dst = placed(image.placed.full_size, region(size), FitMode::Shrink);
        let quad = quad(&pool.frame(&key).unwrap(), &image.placed, dst);
        let mut shaders = ShaderLibrary::new();
        fm_scene::add_shaders(&mut shaders);
        let mut compositor = Compositor::new(&gpu, &shaders, SDR_FORMAT).unwrap();
        let pixels = [size.width, size.height];
        compositor.resize(&gpu, pixels);
        let actual = render(&gpu, pixels, SDR_FORMAT, |view| {
            let mut encoder = gpu.device.create_command_encoder(&Default::default());
            let scene = fm_scene::Scene {
                canvas: [0x18; 3],
                browser: false,
                scrim: 0.0,
                media: fm_scene::Media::Flight(&quad),
                chrome: false,
            };
            compositor.render(&gpu, &mut encoder, view, &DisplayTransform::SRGB, &scene);
            gpu.queue.submit([encoder.finish()]);
        });
        let folder = env!("CARGO_MANIFEST_DIR");
        assert_reference(&gpu, folder, "a-1200x800", &actual, Limit::Steps(3));
    }
}
