//! Opens the first file as fast as possible: the decoder, the GPU, the fonts and the window start
//! side by side.

use std::any::Any;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Read};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use fm_core::{
    ByteSource, Cancel, ColorInfo, DecodeCtx, DecodeError, DecodeReq, Decoded, Limits, Location,
    Mark, MediaKind, MemorySource, PixelBuf, PixelFormat, PlaceId, Quality, SNIFF_LEN, Size,
    SourceKey, SurfaceKey, SurfaceStage, TextureAlpha, TextureClass, TextureDesc, Timeline,
    UploadError, UploadFormat, Uploader, VPath, Version, VfsError, VfsErrorKind, sniff,
};
use fm_engine::{Engine, EngineConfig};
use fm_gpu::{
    DeviceLost, DisplayTransform, FirstFrame, FirstPipeline, GpuContext, GpuOptions, Mat3,
    P3_TO_REC2020, PictureAlpha, PictureData, PictureDraw, PictureError, PictureFormat,
    PictureTexture, PoolHooks, Rect, SDR_FORMAT, SRGB_TO_REC2020, Sampling, ShaderLibrary,
    Software, TexturePool, wgpu,
};
use fm_platform::PlatformEvent;
use fm_scene::{Compositor, Filter, MediaQuad, SurfaceFrame, SurfaceStore};
use fm_ui::Theme;
use winit::window::WindowId;

use crate::event_loop::{Shell, ShellError, Waker};
use crate::host::{self, Renderers};
use crate::open::OpenRequest;
use crate::present::Presented;
use crate::window::SIZE;

/// How long the program waits for a driver that still loads when the last window is closed.
const LEAVE_AFTER: Duration = Duration::from_secs(1);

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
    /// A file that does not open ends the program instead of leaving an empty window.
    must_open: bool,
    /// Better pictures than `picture` are on their way.
    decoding: bool,
    picture: Option<Picture>,
    /// The texture that the compositor draws, and how it is placed.
    drawn: Option<(SurfaceFrame, Placed)>,
    /// Text over the canvas: why there is no picture, or what is wrong with it.
    pub(crate) notice: Option<String>,
    cancel: Cancel,
    /// Stops a decode whose size nobody wants any more.
    detail: Cancel,
    /// Asks the decoder for a picture that fits a larger window.
    sizes: Option<Sender<Wanted>>,
    asked: Size,
    jobs: Option<Sender<Job>>,
    options: GpuOptions,
    /// The GPU thread needs the display connection of the event loop.
    waiting: Option<(Sender<Job>, Receiver<Job>)>,
    gpu_thread: Option<JoinHandle<()>>,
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
    image: Decoded,
    /// The file ends too early or has errors, and a part of the picture is missing.
    damaged: bool,
}

/// Work for the GPU thread.
enum Job {
    Picture(Decoded),
    /// The device is lost. It opens another one and uploads the last picture again.
    Reopen(Software),
    /// The window needs the device of another adapter.
    Adopt(GpuContext),
}

pub(crate) enum Message {
    Picture(Box<Picture>),
    Damaged,
    Failed(FatalError),
    Gpu(Result<Box<Gpu>, FatalError>),
    /// With the generation of its device.
    Pool(Arc<TexturePool>, u64),
    Lost(DeviceLost),
    /// The context of the first window, with fonts.
    Fonts(egui::Context),
    /// The later pipelines of one window.
    Layers(WindowId, Box<Layers>),
    LayersFailed(FatalError),
    /// Events of the engine wait.
    Engine,
    /// Pixels wait for a copy into their texture.
    Upload,
    Platform(PlatformEvent),
    /// The second value says that the only path is a folder.
    Open(OpenRequest, bool),
}

/// What a window needs from the second frame on.
pub(crate) struct Layers {
    pub compositor: Compositor,
    pub renderers: Renderers,
    pub ctx: egui::Context,
    pub generation: u64,
}

/// Messages to the event loop. They may be sent before the loop exists.
#[derive(Default)]
pub(crate) struct Mailbox(Mutex<Inbox>);

#[derive(Default)]
struct Inbox {
    messages: Vec<Message>,
    waker: Option<Waker>,
}

impl Mailbox {
    pub fn send(&self, message: Message) {
        let mut inbox = self.lock();
        inbox.messages.push(message);
        if let Some(waker) = &inbox.waker {
            waker.wake();
        }
    }

    pub fn take(&self) -> Vec<Message> {
        std::mem::take(&mut self.lock().messages)
    }

    fn lock(&self) -> MutexGuard<'_, Inbox> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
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
        let expected = SIZE.to_physical(fm_platform::expected_scale());
        let expected = Size::new(expected.width, expected.height);
        let cancel = Cancel::new();
        let detail = cancel.child();
        let (sizes, requests) = channel();
        let (jobs, work) = channel();
        if let Some(file) = files.first().cloned() {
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
                    mailbox.send(Message::Failed(describe(&error).into()));
                }
            })?;
        }
        {
            let mailbox = mailbox.clone();
            spawn("fonts", move || {
                let ctx = host::prepare(&Theme::new(Default::default()));
                mailbox.send(Message::Fonts(ctx));
            })?;
        }
        let engine = {
            let mailbox = mailbox.clone();
            let config = EngineConfig {
                canvas: expected,
                cache_bytes: None,
            };
            Engine::start(config, Arc::new(move || mailbox.send(Message::Engine)))
        };
        let options = {
            let mailbox = mailbox.clone();
            GpuOptions {
                on_lost: Some(Arc::new(move |lost| mailbox.send(Message::Lost(lost)))),
                ..Default::default()
            }
        };
        let mut startup = Self {
            mailbox,
            engine,
            decoding: !files.is_empty(),
            files,
            title,
            must_open,
            picture: None,
            drawn: None,
            notice: None,
            cancel,
            detail,
            sizes: Some(sizes),
            asked: expected,
            jobs: Some(jobs.clone()),
            options,
            waiting: Some((jobs, work)),
            gpu_thread: None,
        };
        // Only OpenGL on Wayland needs the display connection, so elsewhere the slowest step
        // does not wait for the event loop.
        if !cfg!(target_os = "linux") {
            startup.open_gpu()?;
        }
        Ok(startup)
    }

    /// Connects the results of the threads to the event loop of `shell`.
    pub(crate) fn connect(&mut self, shell: &Shell) -> Result<(), ShellError> {
        self.mailbox.lock().waker = Some(shell.waker());
        self.options.display = Some(Arc::new(shell.display()));
        self.open_gpu()
    }

    fn open_gpu(&mut self) -> Result<(), ShellError> {
        let Some((_, work)) = self.waiting.take() else {
            return Ok(());
        };
        let worker = GpuWorker {
            mailbox: self.mailbox.clone(),
            engine: self.engine.clone(),
            options: self.options.clone(),
            cancel: self.cancel.clone(),
            latest: None,
        };
        self.gpu_thread = Some(spawn("gpu", move || worker.run(&work))?);
        Ok(())
    }

    /// Every object of the lost device has to be gone. Opens the next one on the GPU thread.
    pub(crate) fn device_lost(&mut self, software: Software) {
        self.forget_picture();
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
        self.notice = Some(text);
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
        self.title.clone_from(&text);
        self.notice = Some(text);
        Ok(())
    }

    /// Draws and submits the frame before the layers of the window exist.
    pub(crate) fn draw_first(
        &self,
        gpu: &Gpu,
        view: &wgpu::TextureView,
        size: Size,
        display: &DisplayTransform,
        canvas: [u8; 3],
        with_picture: bool,
    ) {
        let picture = self.picture.as_ref().filter(|_| with_picture);
        let frame = FirstFrame {
            canvas,
            strip: None,
            picture: picture.map(|picture| draw(&picture.texture, &picture.placed, size)),
        };
        let pixels = [size.width, size.height];
        gpu.pipeline
            .render(&gpu.context, view, pixels, display, &frame);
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

    /// The picture for the compositor, in a window of `size`.
    pub(crate) fn quad(&self, size: Size) -> Option<MediaQuad> {
        let (frame, about) = self.drawn.as_ref()?;
        Some(quad(frame, about, size))
    }

    /// Asks for more pixels when the window shows the picture larger than it was decoded.
    pub(crate) fn ask_for_detail(&mut self, size: Size) {
        let Some(picture) = &self.picture else { return };
        if picture.quality != Quality::Fit || size == self.asked {
            return;
        }
        let have = picture.placed.shown;
        let dst = placed(picture.placed.full_size, size);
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
        self.waiting = None;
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
    /// For the upload to the next device.
    latest: Option<Decoded>,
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
            }
            opened = loop {
                match work.recv() {
                    Ok(Job::Picture(image)) => {
                        self.show(&context, &mut pool, &image);
                        self.latest = Some(image);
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
        let pipeline = FirstPipeline::new(&context, &shaders, SDR_FORMAT)?;
        fm_scene::add_shaders(&mut shaders);
        fm_canvas::add_shaders(&mut shaders);
        self.mailbox.send(Message::Gpu(Ok(Box::new(Gpu {
            context: context.clone(),
            pipeline,
            shaders,
            pool: None,
        }))));
        Ok(context)
    }

    fn show(&self, gpu: &GpuContext, pool: &mut Option<Arc<TexturePool>>, image: &Decoded) {
        let shown = self.guarded(|worker| {
            let reduced = reduce(&image.base, gpu.caps.max_texture_2d)?;
            let pixels = reduced.as_ref().unwrap_or(&image.base);
            let key = key(image.quality, pixels.size(), gpu.generation);
            worker.mailbox.send(Message::Picture(Box::new(Picture {
                generation: gpu.generation,
                texture: upload(gpu, pixels)?,
                key,
                placed: Placed {
                    orientation: image.orientation,
                    full_size: image.full_size,
                    shown: image.orientation.apply(pixels.size()),
                },
                quality: image.quality,
            })));
            let pool = pool.get_or_insert_with(|| {
                let pool = worker.pool(gpu);
                worker
                    .mailbox
                    .send(Message::Pool(pool.clone(), gpu.generation));
                pool
            });
            if let Err(error) = to_pool(&**pool, key, pixels, &worker.cancel) {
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

/// Builds the later pipelines of a window beside the event loop.
pub(crate) fn build_layers(
    mailbox: Arc<Mailbox>,
    window: WindowId,
    gpu: &Gpu,
    format: wgpu::TextureFormat,
    ctx: Option<egui::Context>,
    theme: Theme,
) -> Result<JoinHandle<()>, ShellError> {
    let context = gpu.context.clone();
    let shaders = gpu.shaders.clone();
    spawn("layers", move || {
        fm_core::StartupGuard::global().started(fm_core::Subsystem::LaterPipelines);
        let built = catch_unwind(AssertUnwindSafe(|| -> Result<Layers, FatalError> {
            Ok(Layers {
                compositor: Compositor::new(&context, &shaders, format)?,
                renderers: Renderers::new(&context),
                ctx: ctx.unwrap_or_else(|| host::prepare(&theme)),
                generation: context.generation,
            })
        }));
        mailbox.send(
            match built.unwrap_or_else(|_| Err("the GPU driver crashed".into())) {
                Ok(layers) => Message::Layers(window, Box::new(layers)),
                Err(error) => Message::LayersFailed(error),
            },
        );
    })
}

pub(crate) fn spawn(
    name: &str,
    run: impl FnOnce() + Send + 'static,
) -> Result<JoinHandle<()>, ShellError> {
    let thread = thread::Builder::new().name(name.into()).spawn(run);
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
        DecodeError::TooLarge { .. } => "the picture is too large".into(),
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
    let source: Arc<dyn ByteSource> = Arc::new(read(path, &Limits::for_open(), &wanted.cancel)?);
    marks.mark(Mark::FileRead);
    let name = path.file_name().and_then(OsStr::to_str);
    // The time for the read does not count, a slow disk is no fault of the file.
    let limits = Limits::for_open();
    let ctx = DecodeCtx::new(&wanted.cancel, &limits);
    let mut reader = fm_engine::open(&source, name, &ctx)?.reader;
    match reader
        .preview(wanted.size.long_edge(), &ctx)
        .and_then(|preview| preview.map(|image| displayable(image, &limits)).transpose())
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
    let limits = Limits::for_open();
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
        image: displayable(image, &limits)?,
        damaged,
    })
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

/// Brings the pixels into the one layout that is uploaded.
fn displayable(mut image: Decoded, limits: &Limits) -> Result<Decoded, DecodeError> {
    let from = &*image.base;
    let channels = match from.format {
        PixelFormat::Rgba8 => return Ok(image),
        PixelFormat::Gray8 | PixelFormat::Gray16 => 1,
        PixelFormat::Rgba16 => 4,
        other => {
            return Err(DecodeError::damaged(format!(
                "cannot show {other:?} pixels"
            )));
        }
    };
    limits.check_output(PixelFormat::Rgba8.bytes(from.size()))?;
    let mut to = PixelBuf::new(PixelFormat::Rgba8, from.size(), from.alpha)?;
    to.color = from.color.clone();
    to.color_assumed = from.color_assumed;
    let row_bytes = PixelFormat::Rgba8.row_bytes(from.width) as usize;
    let wide = from.format != PixelFormat::Gray8;
    for (y, row) in (0..from.height).zip(to.bytes_mut().chunks_exact_mut(row_bytes)) {
        let from = from.row(y);
        let value = |index: usize| {
            if wide {
                let [a, b] = [from[index * 2], from[index * 2 + 1]];
                ((u32::from(u16::from_ne_bytes([a, b])) * 255 + 32767) / 65535) as u8
            } else {
                from[index]
            }
        };
        for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            *pixel = if channels == 1 {
                let gray = value(x);
                [gray, gray, gray, 255]
            } else {
                [0, 1, 2, 3].map(|channel| value(x * 4 + channel))
            };
        }
    }
    image.base = Arc::new(to);
    Ok(image)
}

/// Pixels that no texture of the GPU can hold, reduced by a whole factor. `None` when they fit.
/// Tiles replace this.
fn reduce(from: &PixelBuf, max_side: u32) -> Result<Option<PixelBuf>, fm_core::AllocError> {
    let factor = from.size().long_edge().div_ceil(max_side.max(1));
    if factor <= 1 {
        return Ok(None);
    }
    let size = Size::new(from.width.div_ceil(factor), from.height.div_ceil(factor));
    let mut to = PixelBuf::new(PixelFormat::Rgba8, size, from.alpha)?;
    to.color = from.color.clone();
    to.color_assumed = from.color_assumed;
    let decode = decode_table();
    let step = factor as usize;
    // Sums of linear light, weighted by alpha, and the number of pixels.
    let mut sums = vec![[0.0f32; 5]; size.width as usize];
    let row_bytes = PixelFormat::Rgba8.row_bytes(size.width) as usize;
    for (y, row) in (0..from.height)
        .step_by(step)
        .zip(to.bytes_mut().chunks_exact_mut(row_bytes))
    {
        sums.fill([0.0; 5]);
        for y in y..(y + factor).min(from.height) {
            let pixels = from.row(y).as_chunks::<4>().0;
            for (sum, group) in sums.iter_mut().zip(pixels.chunks(step)) {
                for [r, g, b, a] in group {
                    let alpha = match from.alpha {
                        fm_core::Alpha::Opaque => 1.0,
                        fm_core::Alpha::Straight => f32::from(*a) / 255.0,
                    };
                    for (sum, value) in sum.iter_mut().zip([r, g, b]) {
                        *sum += decode[usize::from(*value)] * alpha;
                    }
                    sum[3] += alpha;
                    sum[4] += 1.0;
                }
            }
        }
        for (pixel, [r, g, b, alpha, count]) in row.as_chunks_mut::<4>().0.iter_mut().zip(&sums) {
            let weight = alpha.max(f32::MIN_POSITIVE);
            let [r, g, b] = [r, g, b].map(|sum| encode(sum / weight));
            *pixel = [r, g, b, (alpha / count * 255.0).round() as u8];
        }
    }
    Ok(Some(to))
}

/// Multiplies the colours of a row by alpha, in linear light.
fn premultiply(row: &mut [u8], decode: &[f32; 256]) {
    for [r, g, b, a] in row.as_chunks_mut::<4>().0 {
        if *a < 255 {
            let alpha = f32::from(*a) / 255.0;
            for value in [r, g, b] {
                *value = encode(decode[usize::from(*value)] * alpha);
            }
        }
    }
}

/// From 8 bits with the sRGB curve to linear light.
fn decode_table() -> [f32; 256] {
    std::array::from_fn(|value| {
        let value = value as f32 / 255.0;
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    })
}

fn encode(linear: f32) -> u8 {
    let value = if linear <= 0.003_130_8 {
        linear * 12.92
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    };
    (value * 255.0).round() as u8
}

/// Profiles and other curves need the converter of `fm-color`, until then they count as sRGB.
fn to_working(color: &ColorInfo) -> Mat3 {
    match color {
        ColorInfo::DisplayP3
        | ColorInfo::Cicp {
            primaries: 12,
            transfer: 13,
            ..
        } => P3_TO_REC2020,
        _ => SRGB_TO_REC2020,
    }
}

/// Copies the picture into the texture of the first frame.
fn upload(gpu: &GpuContext, pixels: &PixelBuf) -> Result<PictureTexture, PictureError> {
    let data = PictureData {
        width: pixels.width,
        height: pixels.height,
        bytes_per_row: pixels.stride,
        pixels: pixels.bytes(),
        format: PictureFormat::Rgba8Srgb,
        alpha: match pixels.alpha {
            fm_core::Alpha::Opaque => PictureAlpha::Opaque,
            fm_core::Alpha::Straight => PictureAlpha::Straight,
        },
        to_working: to_working(&pixels.color),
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
    pixels: &PixelBuf,
    cancel: &Cancel,
) -> Result<(), UploadError> {
    const BAND: u32 = 64;
    let opaque = pixels.alpha == fm_core::Alpha::Opaque;
    let mut lease = pool.begin(&TextureDesc {
        key,
        size: pixels.size(),
        format: UploadFormat::Rgba8Srgb,
        alpha: if opaque {
            TextureAlpha::Opaque
        } else {
            TextureAlpha::Premultiplied
        },
        to_working: to_working(&pixels.color),
        mips: true,
        class: TextureClass::Pinned,
    })?;
    let decode = decode_table();
    let mut band = Vec::new();
    for first in (0..pixels.height).step_by(BAND as usize) {
        band.clear();
        for y in first..(first + BAND).min(pixels.height) {
            band.extend_from_slice(pixels.row(y));
        }
        if !opaque {
            premultiply(&mut band, &decode);
        }
        lease.write(first, &band, cancel)?;
    }
    lease.finish()
}

/// Where a picture appears in a window of `size`, whatever its decoded size is.
fn placed(full: Size, size: Size) -> Rect {
    Rect::new(0.0, 0.0, size.width as f32, size.height as f32).fit([full.width, full.height])
}

/// One texel per physical pixel.
fn is_exact(about: &Placed, dst: Rect) -> bool {
    [about.shown.width as f32, about.shown.height as f32] == [dst.width, dst.height]
}

fn quad(frame: &SurfaceFrame, about: &Placed, size: Size) -> MediaQuad {
    let dst = placed(about.full_size, size);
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

fn draw<'a>(texture: &'a PictureTexture, about: &Placed, size: Size) -> PictureDraw<'a> {
    let dst = placed(about.full_size, size);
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

    use fm_core::{Alpha, Orientation};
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

    fn pictures(name: &str, first: Size, later: &[Size]) -> Vec<Decoded> {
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

    /// The first frame of a window, drawn without the window.
    fn assert_frame(name: &str, reference: &str, size: Size, limit: Limit) {
        let Some(gpu) = headless() else { return };
        let image = pictures(name, size, &[]).pop().unwrap();
        let texture = upload(&gpu, &image.base).unwrap();
        let placed = Placed {
            orientation: image.orientation,
            full_size: image.full_size,
            shown: image.orientation.apply(image.base.size()),
        };
        let pipeline = FirstPipeline::new(&gpu, &ShaderLibrary::new(), SDR_FORMAT).unwrap();
        let frame = FirstFrame {
            canvas: [0x18; 3],
            strip: None,
            picture: Some(draw(&texture, &placed, size)),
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
        assert_frame("a.jpg", "a-1200x800", Size::new(1200, 800), Limit::SHADED);
    }

    #[test]
    fn a_turned_picture_is_reduced_to_the_window() {
        // FLIP counts rounding by a single step on this gradient as more than its limit.
        assert_frame("b.jpg", "b-300x300", Size::new(300, 300), Limit::Steps(1));
    }

    #[test]
    fn a_preview_comes_first_and_larger_windows_get_more_detail() {
        let quality = |images: &[Decoded]| images.iter().map(|i| i.quality).collect::<Vec<_>>();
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
    fn gray_and_16_bit_pixels_become_rgba() {
        let convert = |format, bytes: &[u8], limits: &Limits| {
            let base = picture(format, Size::new(1, 1), Alpha::Straight, bytes);
            let image = Decoded {
                base: Arc::new(base),
                gain_map: None,
                second_eye: None,
                orientation: Orientation::Normal,
                full_size: Size::new(1, 1),
                quality: Quality::Full,
            };
            displayable(image, limits).map(|image| image.base.bytes().to_vec())
        };
        let limits = Limits::for_open();
        let wide =
            |values: &[u16]| -> Vec<u8> { values.iter().flat_map(|v| v.to_ne_bytes()).collect() };
        let gray = convert(PixelFormat::Gray8, &[7], &limits);
        assert_eq!(gray.unwrap(), [7, 7, 7, 255]);
        let gray = convert(PixelFormat::Gray16, &wide(&[0xffff]), &limits);
        assert_eq!(gray.unwrap(), [255; 4]);
        let rgba = convert(PixelFormat::Rgba16, &wide(&[0, 257, 514, 0x8080]), &limits);
        assert_eq!(rgba.unwrap(), [0, 1, 2, 128]);
        let tight = Limits {
            max_output_bytes: 3,
            ..limits
        };
        assert!(convert(PixelFormat::Gray8, &[7], &tight).is_err());
    }

    #[test]
    fn large_pictures_are_reduced_in_linear_light() {
        let bytes = [[0, 0, 0, 255], [255, 255, 255, 255], [9, 9, 9, 255]].concat();
        let size = Size::new(3, 1);
        let image = picture(PixelFormat::Rgba8, size, Alpha::Opaque, &bytes);
        assert!(reduce(&image, 3).unwrap().is_none());
        let small = reduce(&image, 2).unwrap().unwrap();
        assert_eq!(small.size(), Size::new(2, 1));
        assert_eq!(small.bytes(), [188, 188, 188, 255, 9, 9, 9, 255]);

        // A transparent pixel has no colour that could leak.
        let bytes = [[255, 0, 0, 255], [0, 255, 0, 0]].concat();
        let image = picture(PixelFormat::Rgba8, Size::new(2, 1), Alpha::Straight, &bytes);
        let small = reduce(&image, 1).unwrap().unwrap();
        assert_eq!(small.bytes(), [255, 0, 0, 128]);
    }

    #[test]
    fn alpha_is_multiplied_in_linear_light() {
        let mut row = [[255, 0, 255, 128], [255, 7, 0, 255], [255, 255, 255, 0]].concat();
        premultiply(&mut row, &decode_table());
        assert_eq!(row, [188, 0, 188, 128, 255, 7, 0, 255, 0, 0, 0, 0]);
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
        let key = key(image.quality, image.base.size(), gpu.generation);
        to_pool(&*pool, key, &image.base, &Cancel::new()).unwrap();
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        assert!(!pool.record(&gpu, &mut encoder, u64::MAX));
        gpu.queue.submit([encoder.finish()]);
        pool.submitted(&gpu);

        let placed = Placed {
            orientation: image.orientation,
            full_size: image.full_size,
            shown: image.orientation.apply(image.base.size()),
        };
        let quad = quad(&pool.frame(&key).unwrap(), &placed, size);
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
        assert_reference(&gpu, folder, "a-1200x800", &actual, Limit::SHADED);
    }
}
