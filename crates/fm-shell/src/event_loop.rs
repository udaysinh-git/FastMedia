use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use std::{fs, io};

use fm_config::schema::Store;
use fm_config::{Keys, OpenRule, Settings};
use fm_core::{Location, Mark, PlaceId, Timeline, VPath, ViewId};
use fm_engine::{Command as EngineCommand, Engine, Event, ThumbKinds};
use fm_gpu::{Software, SurfaceError};
use fm_platform::{EventSink, PlatformEvent};
use fm_ui::t;
use fm_ui::theme::{FontStage, install_fonts};
use fm_ui::widgets::Notice;
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{
    ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy, OwnedDisplayHandle,
};
use winit::window::WindowId;

use crate::ahead;
use crate::args::remote_url;
use crate::bench;
use crate::browser::{self, Way};
use crate::commands::{self, Request, StateCx};
use crate::files;
use crate::input::Keymap;
use crate::keep;
use crate::log;
use crate::menu;
use crate::open::{OpenRequest, Placement, WindowSummary, place_open};
use crate::present::{Presented, Screen};
use crate::redraw::{Dirty, Timer};
#[cfg(feature = "automation")]
use crate::script::{Script, ScriptStep};
use crate::settings::{self, Change};
use crate::shutdown;
use crate::startup::{
    Config, FatalError, Gpu, Layers, Message, Startup, build_layers, leave, spawn, was_full_screen,
};
use crate::state::{Mode, Origin, WindowState};
use crate::system::System;
use crate::viewer;
use crate::window::AppWindow;

/// For the last frames, when the program ends.
const GPU_REST: Duration = Duration::from_millis(300);
/// The window appears after this time even if no picture is ready.
const SHOW_AFTER: Duration = Duration::from_millis(100);
/// A busy swapchain is asked again after this time, then after twice as long each time.
const RETRY_AFTER: Duration = Duration::from_millis(100);
const RETRY_OCCLUDED_AFTER: Duration = Duration::from_secs(1);
/// Events of the engine wait for the next frame, but not for a window that shows none.
const ENGINE_WAITS: Duration = Duration::from_millis(50);
/// A script looks this often whether the interface is there.
#[cfg(feature = "automation")]
const LAYERS: Duration = Duration::from_millis(20);
const RETRY_AT_MOST: Duration = Duration::from_secs(5);
/// For the threads of the engine at the end.
const SHUTDOWN: Duration = Duration::from_secs(1);

/// As many are listed when a script fails, or at its end with `FASTMEDIA_FRAME_LOG`.
#[cfg(feature = "automation")]
const FRAMES: usize = 30;
/// Until then the window of a script is at rest.
#[cfg(feature = "automation")]
const SEND_AFTER: Duration = Duration::from_secs(1);

const WAKE: u32 = 1;
const WAKE_MEDIA: u32 = 2;
const WAKE_LOST: u32 = 4;
const WAKE_OPEN: u32 = 8;
const WAKE_CLOSE: u32 = 16;

#[derive(Debug, thiserror::Error)]
pub enum ShellError {
    #[error("cannot run the event loop: {0}")]
    EventLoop(#[from] winit::error::EventLoopError),
    #[error("the system library {0} is missing")]
    MissingLibrary(&'static str),
    #[error("cannot create the window: {0}")]
    Window(#[from] winit::error::OsError),
    #[error("cannot start a thread: {0}")]
    Thread(io::Error),
    #[error("{0}")]
    Fatal(FatalError),
    #[error("cannot write the timing file: {0}")]
    Timing(io::Error),
    #[error("the script failed: {0}")]
    Script(String),
}

#[derive(Debug, Default)]
pub struct Options {
    /// A preview does not count.
    pub exit_after_first_frame: bool,
    /// Receives the marks of `Timeline::global` at the same moment.
    pub timing_json: Option<PathBuf>,
    /// Commands to replay, see `script`. Does nothing without the `automation` feature.
    pub script: Option<PathBuf>,
    /// Prints the times of the last frames of each window when it closes.
    pub frame_log: bool,
    /// Ends the process when it is still there some seconds after the event loop. Only for a program
    /// that ends after [`Shell::run`].
    pub watchdog: bool,
}

#[derive(Debug)]
struct Wake;

/// Wakes the event loop from any thread. Never blocks. Calls before the loop runs are kept, and
/// several calls between two turns of the loop count as one.
#[derive(Clone)]
pub struct Waker {
    proxy: EventLoopProxy<Wake>,
    pending: Arc<AtomicU32>,
}

impl Waker {
    /// Something waits in the mailbox.
    pub(crate) fn wake(&self) {
        self.send(WAKE);
    }

    /// The media of the windows has changed, for example by a new video frame. The next frame draws
    /// it between the layers as they are, without a pass of egui.
    pub fn media(&self) {
        self.send(WAKE_MEDIA);
    }

    /// For tests: behaves as if the driver had been reset.
    #[doc(hidden)]
    pub fn lose_device(&self) {
        self.send(WAKE_LOST);
    }

    /// For tests: opens an empty window.
    #[doc(hidden)]
    pub fn open_window(&self) {
        self.send(WAKE_OPEN);
    }

    /// For tests: closes the newest window.
    #[doc(hidden)]
    pub fn close_window(&self) {
        self.send(WAKE_CLOSE);
    }

    fn send(&self, what: u32) {
        if self.pending.fetch_or(what, Ordering::AcqRel) == 0 {
            // The loop has ended if this fails, and then nobody is left to wake.
            let _ = self.proxy.send_event(Wake);
        }
    }
}

/// What the loop has done so far, over all windows. At rest the numbers stay the same.
#[derive(Clone, Default)]
pub struct Counters(Arc<Counts>);

#[derive(Default)]
struct Counts {
    frames: AtomicU64,
    passes: AtomicU64,
    turns: AtomicU64,
    windows: AtomicU32,
    devices: AtomicU32,
}

impl Counters {
    /// Presented frames.
    pub fn frames(&self) -> u64 {
        self.0.frames.load(Ordering::Relaxed)
    }

    /// Passes of egui.
    pub fn passes(&self) -> u64 {
        self.0.passes.load(Ordering::Relaxed)
    }

    /// How often the loop was about to sleep.
    pub fn turns(&self) -> u64 {
        self.0.turns.load(Ordering::Relaxed)
    }

    /// Open windows.
    pub fn windows(&self) -> u32 {
        self.0.windows.load(Ordering::Relaxed)
    }

    /// GPU devices that were opened, the first one included.
    pub fn devices(&self) -> u32 {
        self.0.devices.load(Ordering::Relaxed)
    }

    pub(crate) fn passed(&self) {
        self.0.passes.fetch_add(1, Ordering::Relaxed);
    }
}

/// The event loop before it runs. Create it on the main thread, once per process.
pub struct Shell {
    event_loop: EventLoop<Wake>,
    waker: Waker,
    counters: Counters,
}

/// What all windows use.
pub(crate) struct Shared {
    pub engine: Engine,
    pub gpu: Option<Box<Gpu>>,
    /// The texture pool has copies that no encoder has recorded.
    pub uploads: bool,
    pub sink: EventSink,
    pub counters: Counters,
    pub waker: Waker,
}

impl Shell {
    pub fn new() -> Result<Self, ShellError> {
        if let Some(library) = fm_platform::missing_library() {
            return Err(ShellError::MissingLibrary(library));
        }
        let making = bench::start::step("event loop");
        let event_loop = EventLoop::with_user_event().build()?;
        drop(making);
        Timeline::global().mark(Mark::LoopReady);
        let waker = Waker {
            proxy: event_loop.create_proxy(),
            pending: Arc::default(),
        };
        Ok(Self {
            event_loop,
            waker,
            counters: Counters::default(),
        })
    }

    pub fn waker(&self) -> Waker {
        self.waker.clone()
    }

    pub fn counters(&self) -> Counters {
        self.counters.clone()
    }

    /// OpenGL on Wayland needs it to make a surface.
    pub(crate) fn display(&self) -> OwnedDisplayHandle {
        self.event_loop.owned_display_handle()
    }

    /// Returns when the last window is closed, or after the first frame if the options say so.
    pub fn run(self, options: Options, mut startup: Startup) -> Result<(), ShellError> {
        #[cfg(feature = "automation")]
        let script = options.script.clone().map(Script::load).transpose();
        #[cfg(feature = "automation")]
        let script = script.map_err(ShellError::Script)?;
        startup.connect(&self)?;
        let mailbox = startup.mailbox.clone();
        let sink: EventSink = Arc::new(move |event| mailbox.send(Message::Platform(event)));
        if let Err(error) = fm_platform::install(&sink) {
            tracing::warn!(%error, "files opened by the system do not arrive");
        }
        let early = if startup.is_plain() {
            Early::Expected
        } else {
            Early::None
        };
        let mut app = App {
            options,
            shared: Shared {
                engine: startup.engine.clone(),
                gpu: None,
                uploads: false,
                sink,
                counters: self.counters,
                waker: self.waker.clone(),
            },
            startup,
            windows: Vec::new(),
            closed: Vec::new(),
            views: 0,
            uses: 0,
            pending: self.waker.pending,
            fonts: None,
            early,
            config: None,
            system: System::default(),
            losses: Losses::default(),
            pictured: false,
            finished: false,
            threads: Vec::new(),
            #[cfg(feature = "automation")]
            script,
            result: Ok(()),
            engine_waits: None,
        };
        let ran = self.event_loop.run_app(&mut app);
        // What the user has chosen first, in case a later stage hangs.
        shutdown::stage("settings file");
        if let Some(config) = &app.config {
            config.reload.finish(SHUTDOWN);
        }
        // Before the window that the media panel belongs to.
        shutdown::stage("media panel");
        app.system = System::default();
        shutdown::stage("windows");
        app.windows.append(&mut app.closed);
        app.leave_a_busy_gpu();
        app.windows.clear();
        shutdown::stage("GPU device");
        app.shared.gpu = None;
        shutdown::stage("pipeline threads");
        app.threads.drain(..).for_each(leave);
        shutdown::stage("engine threads");
        app.shared.engine.shutdown(SHUTDOWN);
        shutdown::stage("state file");
        keep::finish(SHUTDOWN);
        shutdown::stage("GPU thread");
        ran?;
        app.result
    }
}

/// The pipelines of the interface for a start without a picture, made before the window needs them.
enum Early {
    /// The window asks for its own, after the first frame.
    None,
    Expected,
    Ready(Box<Layers>),
}

struct App {
    options: Options,
    shared: Shared,
    startup: Startup,
    windows: Vec<AppWindow>,
    /// The last window, once the user has closed it. It goes when the event loop has ended.
    closed: Vec<AppWindow>,
    /// Views given out so far.
    views: u32,
    /// Counts how often a window got the focus.
    uses: u64,
    pending: Arc<AtomicU32>,
    /// A context with fonts that no window has taken yet.
    fonts: Option<egui::Context>,
    early: Early,
    /// `None` until the files are read.
    config: Option<Box<Config>>,
    system: System,
    losses: Losses,
    /// A frame with a picture or its preview has been presented.
    pictured: bool,
    /// The final frame of the start has been presented.
    finished: bool,
    /// They use the driver, so the program waits for them.
    threads: Vec<JoinHandle<()>>,
    #[cfg(feature = "automation")]
    script: Option<Script>,
    result: Result<(), ShellError>,
    /// Since then the engine has events that nobody has looked at.
    engine_waits: Option<Instant>,
}

impl App {
    fn open_window(
        &mut self,
        event_loop: &ActiveEventLoop,
        mode: Mode,
        activation: Option<String>,
    ) -> Result<usize, ShellError> {
        let first = self.views == 0;
        let title = if first { &self.startup.title } else { "" };
        let view = ViewId(self.views);
        let mut window = AppWindow::open(event_loop, &self.shared, view, mode, title, activation)?;
        Timeline::global().mark(Mark::WindowReady);
        self.views += 1;
        window.first = first;
        if let Some(config) = &self.config {
            window.configure(config);
        }
        if first && fm_platform::cloak(&window.window, true) {
            // Beside the driver that still loads. The swapchain then has the right size at once.
            window.cloaked = true;
            fm_platform::paint_canvas(&window.window, window.canvas());
            appear(&mut window);
        }
        window.timers.set(Timer::Show, Instant::now() + SHOW_AFTER);
        self.windows.push(window);
        let count = &self.shared.counters.0.windows;
        count.fetch_add(1, Ordering::Relaxed);
        let index = self.windows.len() - 1;
        self.attach_screen(index)?;
        Ok(index)
    }

    /// Leaves the event loop. What the windows remember is kept first, in case a later step hangs.
    fn quit(&mut self, event_loop: &ActiveEventLoop) {
        for window in &mut self.windows {
            keep_window(window);
            viewer::remember::closing(&mut window.state.viewer);
            viewer::tools::save::closing(&mut window.state, &self.shared.engine);
        }
        let problem = self.result.as_ref().err().map(ToString::to_string);
        shutdown::begin(self.options.watchdog, problem);
        event_loop.exit();
    }

    /// The last window takes the program with it, and with that the work on files.
    fn may_close(&mut self, index: usize) -> bool {
        self.windows.len() > 1 || self.may_end(index, "window.close")
    }

    /// If not, this window asks the user.
    fn may_end(&mut self, index: usize, command: &'static str) -> bool {
        let window = &mut self.windows[index];
        if files::leave::may_end(&mut window.state, command) {
            return true;
        }
        // It can be closed from the taskbar.
        window.window.set_minimized(false);
        window.window.focus_window();
        window.window.request_redraw();
        false
    }

    fn close_window(&mut self, event_loop: &ActiveEventLoop, index: usize) {
        let mut window = self.windows.remove(index);
        keep_window(&window);
        viewer::remember::closing(&mut window.state.viewer);
        // The rest can take a while.
        window.window.set_visible(false);
        if self.options.frame_log {
            eprint!("{}", window.log);
        }
        let engine = &self.shared.engine;
        viewer::tools::save::closing(&mut window.state, engine);
        engine.close_view(window.state.view);
        if let Some(set) = window.state.set
            && self.windows.iter().all(|w| w.state.set != Some(set))
        {
            engine.send(EngineCommand::CloseSet(set));
        }
        let count = &self.shared.counters.0.windows;
        count.fetch_sub(1, Ordering::Relaxed);
        if self.windows.is_empty() {
            self.closed.push(window);
            self.quit(event_loop);
        }
    }

    /// To drop a swapchain or a device means to wait until the GPU has drawn all it was given. That
    /// takes seconds without a real GPU, after a film that fills the window. So what still has work
    /// stays, and goes with the process.
    fn leave_a_busy_gpu(&mut self) {
        let Some(gpu) = &self.shared.gpu else { return };
        if gpu.context.rests_within(GPU_REST) {
            return;
        }
        tracing::info!("the GPU still draws, the program ends without it");
        for window in &mut self.windows {
            window.window.set_visible(false);
            std::mem::forget(window.screen.take());
        }
        std::mem::forget(gpu.context.clone());
        shutdown::leave_gpu();
    }

    /// Makes the swapchain of a window once there is a device.
    fn attach_screen(&mut self, index: usize) -> Result<(), ShellError> {
        let Some(gpu) = &self.shared.gpu else {
            return Ok(());
        };
        let window = &mut self.windows[index];
        let making = bench::start::step("swapchain");
        let screen = Screen::new(&gpu.context, window.window.clone());
        drop(making);
        match screen {
            Ok(screen) => {
                Timeline::global().mark(Mark::SurfaceReady);
                window.screen = Some(screen);
                window.slow_queue = false;
                window.state.dirty |= Dirty::DISPLAY;
                Ok(())
            }
            Err(error) => {
                tracing::warn!(%error, "the device does not suit the window");
                let Some(gpu) = self.drop_device() else {
                    return Ok(());
                };
                // The adapter was chosen before the window existed.
                let window = self.windows[index].window.clone();
                match error {
                    SurfaceError::Unsupported(_) if self.losses.is_first_misfit() => self
                        .startup
                        .adopt(&gpu.context, window)
                        .map_err(ShellError::Fatal),
                    // A device that was lost a moment ago refuses new surfaces too.
                    _ if gpu.context.is_lost() => self.reopen(),
                    error => Err(ShellError::Fatal(error.into())),
                }
            }
        }
    }

    /// Drops every object of the device and returns the device itself.
    fn drop_device(&mut self) -> Option<Box<Gpu>> {
        for window in &mut self.windows {
            window.device_lost();
        }
        self.shared.uploads = false;
        self.early = Early::None;
        let gpu = self.shared.gpu.take()?;
        self.shared.engine.gpu_lost();
        Some(gpu)
    }

    fn reopen(&mut self) -> Result<(), ShellError> {
        let software = match self.losses.next(Instant::now()) {
            Recovery::Reopen => Software::LastResort,
            Recovery::Software => {
                tracing::warn!("the GPU fails again and again, drawing without it");
                Software::Only
            }
            Recovery::GiveUp => {
                let error = "the GPU device was lost too often";
                return Err(ShellError::Fatal(error.into()));
            }
        };
        self.startup.device_lost(software);
        Ok(())
    }

    fn device_lost(&mut self) -> Result<(), ShellError> {
        match self.drop_device() {
            Some(_) => self.reopen(),
            // Another report of the same loss.
            None => Ok(()),
        }
    }

    /// Takes in what other threads have finished.
    fn receive(&mut self, event_loop: &ActiveEventLoop) -> Result<(), ShellError> {
        for message in self.startup.mailbox.take() {
            let _step = bench::start::step(message.name());
            match message {
                Message::Picture(picture) => {
                    // One of the last device can still be on its way after a loss.
                    if self.is_current(picture.generation) {
                        self.startup.picture(*picture);
                        self.dirty_first(Dirty::MEDIA);
                    }
                }
                Message::Damaged => {
                    self.startup.damaged();
                }
                Message::Failed(error) => {
                    self.startup.failed(error).map_err(ShellError::Fatal)?;
                    self.dirty_first(Dirty::MEDIA);
                }
                Message::Folder => {
                    self.startup.folder();
                    self.dirty_first(Dirty::MEDIA);
                }
                Message::Config(config) => {
                    Keymap::set_current(Arc::clone(&config.keymap));
                    let engine = &self.shared.engine;
                    engine.set_thumb_folder(&config.thumbs, config.thumbs_limit);
                    follow(engine, &config.settings);
                    for window in &mut self.windows {
                        window.configure(&config);
                    }
                    if let Some(window) = self.windows.first_mut() {
                        for problem in &config.problems {
                            window.state.viewer.say(Notice::new(problem.as_str()));
                        }
                    }
                    if let Some(folder) = &config.first_folder
                        && let Some(window) = self.windows.first_mut()
                        && let Some(open) = browser::begin(&mut window.state, folder)
                    {
                        window.run(engine, vec![open], Instant::now());
                    }
                    self.config = Some(config);
                }
                Message::Settings(problems) => {
                    self.settings_changed();
                    if let Some(window) = self.windows.first_mut() {
                        for problem in problems {
                            window.state.viewer.say(Notice::new(problem));
                        }
                    }
                }
                Message::Keys(keys, problems) => {
                    self.use_keys(&keys);
                    if let Some(window) = self.windows.first_mut() {
                        for problem in problems {
                            window.state.viewer.say(Notice::new(problem));
                        }
                    }
                }
                Message::Repaint(id) => {
                    if let Some(window) = self.windows.iter_mut().find(|w| w.window.id() == id) {
                        window.state.dirty |= Dirty::CHROME;
                    }
                }
                Message::Gpu(opened) => {
                    self.shared.gpu = Some(opened.map_err(ShellError::Fatal)?);
                    let devices = &self.shared.counters.0.devices;
                    devices.fetch_add(1, Ordering::Relaxed);
                    for index in 0..self.windows.len() {
                        self.attach_screen(index)?;
                    }
                }
                Message::Pool(pool, generation) => {
                    if self.is_current(generation)
                        && let Some(gpu) = &mut self.shared.gpu
                    {
                        self.shared.engine.gpu_ready(pool.clone());
                        gpu.pool = Some(pool);
                    }
                }
                Message::Lost(lost) => {
                    if self.is_current(lost.generation) {
                        tracing::warn!(lost.message, "the GPU device was lost");
                        self.device_lost()?;
                    }
                }
                Message::Fonts(ctx) => self.fonts = Some(ctx),
                Message::Layers(id, layers) => {
                    if let Some(window) = self.windows.iter_mut().find(|w| w.window.id() == id) {
                        window.attach_layers(&self.shared, &self.startup.mailbox, *layers);
                        Timeline::global().mark(Mark::LayersReady);
                    }
                }
                Message::EarlyLayers(layers) => {
                    // They can be faster than the message with their device.
                    let now = self.shared.gpu.as_ref().map(|gpu| gpu.context.generation);
                    let layers =
                        layers.filter(|layers| now.is_none_or(|now| now == layers.generation));
                    self.early = layers.map_or(Early::None, Early::Ready);
                }
                Message::Thread(thread) => self.threads.push(thread),
                Message::LayersFailed(error) => {
                    let lost = self.shared.gpu.as_ref();
                    // Then the next device builds them again.
                    if !lost.is_none_or(|gpu| gpu.context.is_lost()) {
                        return Err(ShellError::Fatal(error));
                    }
                }
                Message::Engine => {
                    self.engine_waits.get_or_insert_with(Instant::now);
                }
                Message::Upload => {
                    self.shared.uploads = true;
                    self.dirty_all(Dirty::MEDIA);
                }
                Message::Platform(event) => self.platform_event(event),
                Message::Open(request, is_folder) => {
                    self.open(event_loop, &request, is_folder)?;
                }
            }
        }
        Ok(())
    }

    /// Everything that runs takes over the newest settings.
    fn settings_changed(&mut self) {
        let Some(config) = &mut self.config else {
            return;
        };
        let new = config.reload.settings();
        settings::tune(&new);
        if new != config.settings {
            let engine = &self.shared.engine;
            follow(engine, &new);
            if new.storage.thumbnails_mb != config.settings.storage.thumbnails_mb {
                engine.set_thumb_limit(ahead::limit(&new, &config.thumbs));
            }
            let profiles = |settings: &Settings| settings.is_on("image.use_profiles");
            if profiles(&new) != profiles(&config.settings) {
                engine.decode_again();
            }
        }
        for window in &mut self.windows {
            window.settings_changed(&new);
        }
        config.settings = new;
    }

    /// Every window, its buttons and its menus go by these keys from now on.
    fn use_keys(&mut self, keys: &Keys) {
        let (keymap, problems) = Keymap::with_user(keys);
        for problem in problems {
            tracing::warn!(?problem, "keys.toml");
        }
        let keymap = Arc::new(keymap);
        Keymap::set_current(Arc::clone(&keymap));
        for window in &mut self.windows {
            window.set_keymap(Arc::clone(&keymap));
        }
        if let Some(config) = &mut self.config {
            config.keymap = keymap;
        }
    }

    /// From the settings page.
    fn change_settings(&mut self, changes: &[Change]) {
        let Some(config) = &self.config else {
            return;
        };
        let is_usual = |change: &&Change| change.setting.store == Store::State;
        let (usual, others): (Vec<_>, Vec<_>) = changes.iter().partition(is_usual);
        if !usual.is_empty() {
            for change in usual {
                settings::usual::keep(change);
            }
            for window in &mut self.windows {
                browser::take_usual_again(&mut window.state);
            }
        }
        let others = others.into_iter();
        let others: Vec<_> = others
            .map(|change| (change.setting, change.value.clone()))
            .collect();
        config.reload.change(&others, &self.startup.mailbox);
        self.settings_changed();
    }

    fn is_current(&self, generation: u64) -> bool {
        let gpu = self.shared.gpu.as_ref();
        gpu.is_some_and(|gpu| gpu.context.generation == generation)
    }

    fn dirty_all(&mut self, dirty: Dirty) {
        for window in &mut self.windows {
            window.state.dirty |= dirty;
        }
    }

    fn dirty_first(&mut self, dirty: Dirty) {
        for window in self.windows.iter_mut().filter(|window| window.first) {
            window.state.dirty |= dirty;
        }
    }

    fn engine_events(&mut self) {
        self.engine_waits = None;
        let mut events = Vec::new();
        self.shared.engine.drain(&mut events);
        for event in &events {
            match event {
                Event::SetOpened { op, set, focus } => {
                    Timeline::global().mark(Mark::Listed);
                    if let Some(config) = &self.config {
                        // With the places as they are now.
                        let rules = ahead::rules(&config.settings);
                        self.shared.engine.set_index_rules(rules);
                    }
                    let window = self.windows.iter_mut().find(|w| w.opening == Some(*op));
                    if let Some(old) = window.and_then(|window| window.set_opened(*set, *focus))
                        && self.windows.iter().all(|w| w.state.set != Some(old))
                    {
                        self.shared.engine.send(EngineCommand::CloseSet(old));
                    }
                }
                Event::OpenFailed { op, error } => {
                    for window in &mut self.windows {
                        if window.opening == Some(*op) {
                            window.opening = None;
                            window.state.browser.failed();
                            let text = t!("view-not-opened", reason = error.to_string());
                            let engine = &self.shared.engine;
                            let is_empty = window.state.mode == Mode::Browser
                                && browser::current(&window.state, engine).is_none();
                            if window.state.set.is_some() && !is_empty {
                                window.state.viewer.say(Notice::new(text));
                            } else {
                                window.state.viewer.failed = Some(text);
                            }
                            window.state.dirty |= Dirty::CHROME;
                        }
                    }
                }
                _ => {}
            }
            for window in &mut self.windows {
                viewer::event(&mut window.state, event, &self.shared.engine);
                browser::event(&mut window.state, event, &self.shared.engine);
            }
        }
    }

    fn platform_event(&mut self, event: PlatformEvent) {
        match event {
            PlatformEvent::OpenFiles(paths) => self.ask_to_open(OpenRequest {
                paths,
                ..OpenRequest::default()
            }),
            PlatformEvent::Menu(command) => {
                let window = self
                    .windows
                    .iter_mut()
                    .max_by_key(|window| window.last_used);
                if let (Some(window), Some(command)) = (window, commands::parse(&command)) {
                    window.run(&self.shared.engine, vec![command], Instant::now());
                }
            }
            PlatformEvent::StripClick(id, button) => {
                if let Some(window) = self.windows.iter_mut().find(|w| w.window.id() == id) {
                    window.click_strip(button);
                }
            }
            PlatformEvent::StripHover(id, button) => {
                if let Some(window) = self.windows.iter_mut().find(|w| w.window.id() == id) {
                    window.state.viewer.hover = button;
                    window.state.dirty |= Dirty::CHROME;
                }
            }
            PlatformEvent::MediaKey(key) => {
                self.system
                    .press(key, &mut self.windows, &self.shared.engine);
            }
            PlatformEvent::StripPointer(id, at) => {
                if let Some(window) = self.windows.iter_mut().find(|w| w.window.id() == id) {
                    let scale = window.scale();
                    follow_strip_pointer(&mut window.state, at, scale, Instant::now());
                }
            }
            _ => {}
        }
    }

    /// Looks at the paths on another thread, since a network folder can take seconds to answer.
    fn ask_to_open(&mut self, request: OpenRequest) {
        let mailbox = self.startup.mailbox.clone();
        let asked = spawn("open", move || {
            let is_folder = matches!(&request.paths[..], [path] if path.is_dir());
            mailbox.send(Message::Open(request, is_folder));
        });
        if let Err(error) = asked {
            tracing::error!(%error, "cannot open the files");
        }
    }

    fn open(
        &mut self,
        event_loop: &ActiveEventLoop,
        request: &OpenRequest,
        is_folder: bool,
    ) -> Result<(), ShellError> {
        let windows: Vec<_> = self
            .windows
            .iter()
            .map(|window| WindowSummary {
                view: window.state.view,
                mode: window.state.mode,
                busy: viewer::is_busy(&window.state),
                last_used: window.last_used,
            })
            .collect();
        let config = self.config.as_ref();
        let rule = config.map_or(OpenRule::default(), |config| config.settings.open);
        let placement = place_open(request, is_folder, &windows, rule);
        let index = match placement {
            Placement::New { mode } => {
                self.open_window(event_loop, mode, request.activation.clone())?
            }
            Placement::Reuse(view) => {
                let index = self.windows.iter().position(|w| w.state.view == view);
                let Some(index) = index else { return Ok(()) };
                fm_platform::raise(&self.windows[index].window, request.activation.as_deref());
                index
            }
        };
        self.send_open(index, &request.paths, is_folder);
        Ok(())
    }

    /// Asks the engine for the set. The answer comes as an event.
    fn send_open(&mut self, index: usize, paths: &[PathBuf], is_folder: bool) {
        if let Some(url) = paths.first().and_then(|path| remote_url(path)) {
            return self.send_open_url(index, url);
        }
        // Only the working folder is needed for this, not the disk.
        let paths = paths
            .iter()
            .map(|path| std::path::absolute(path).unwrap_or_else(|_| path.clone()));
        let mut files: Vec<_> = paths.collect();
        if files.is_empty() {
            return;
        }
        let scale = self.windows[index].scale();
        let state = &mut self.windows[index].state;
        state.page.close();
        state.viewer.selection = files.len() > 1;
        state.mode = if is_folder {
            Mode::Browser
        } else {
            Mode::Viewer {
                from: Origin::System,
            }
        };
        state.dirty = Dirty::all();
        let command = if is_folder {
            let folder = files.swap_remove(0);
            if !browser::expects(state, &folder) {
                browser::visit(state, &self.shared.engine, folder.clone(), Way::New, None);
            }
            let view = state.browser.opening_view(&folder);
            let first = state.browser.first_screen(scale);
            EngineCommand::OpenFolder {
                at: Location {
                    place: PlaceId::LOCAL,
                    path: VPath::local(folder),
                    member: None,
                },
                view,
                first,
            }
        } else {
            EngineCommand::OpenFiles { files, focus: 0 }
        };
        self.windows[index].opening = Some(self.shared.engine.send(command));
    }

    /// The browser keeps the address of a folder in the place of its path.
    fn send_open_url(&mut self, index: usize, url: &str) {
        let engine = &self.shared.engine;
        let scale = self.windows[index].scale();
        let state = &mut self.windows[index].state;
        state.page.close();
        state.viewer.selection = false;
        state.dirty = Dirty::all();
        if fm_engine::is_remote_file(url) {
            state.mode = Mode::Viewer {
                from: Origin::System,
            };
        } else {
            state.mode = Mode::Browser;
            if !browser::expects(state, url.as_ref()) {
                browser::visit(state, engine, url.into(), Way::New, None);
            }
        }
        let command = EngineCommand::OpenUrl {
            url: url.to_owned(),
            view: state.browser.opening_view(url.as_ref()),
            first: state.browser.first_screen(scale),
        };
        self.windows[index].opening = Some(engine.send(command));
    }

    /// Carries out what the commands of a window have asked for.
    fn serve_requests(&mut self, event_loop: &ActiveEventLoop) -> Result<(), ShellError> {
        let mut index = 0;
        while index < self.windows.len() {
            let requests = std::mem::take(&mut self.windows[index].requests);
            let view = self.windows[index].state.view;
            for request in requests {
                match request {
                    Request::Quit => {
                        if self.may_end(index, "app.quit") {
                            self.quit(event_loop);
                        }
                    }
                    Request::CloseWindow => {
                        if self.may_close(index) {
                            self.close_window(event_loop, index);
                            break;
                        }
                    }
                    Request::NewWindow => {
                        self.open_window(event_loop, Mode::Browser, None)?;
                    }
                    Request::SetFullScreen(on) => self.windows[index].set_full_screen(on),
                    Request::SetOnTop(on) => self.windows[index].set_on_top(on),
                    Request::Open(request) => self.ask_to_open(request),
                    Request::OpenHere(files) => self.send_open(index, &files, false),
                    Request::CopyText(text) => self.windows[index].copy_text(text),
                    Request::Keys(keys) => {
                        self.use_keys(&keys);
                        if let Some(config) = &self.config {
                            config.reload.change_keys(keys, &self.startup.mailbox);
                        }
                    }
                    Request::Change(changes) => self.change_settings(&changes),
                    Request::ShowSettingsFile => {
                        if let Some(config) = &self.config {
                            settings::show_file(config.reload.paths(), &self.startup.mailbox);
                        }
                    }
                    Request::OpenFolder(folder) => self.send_open(index, &[folder], true),
                }
            }
            // A closed window leaves its place to the next one.
            let still_there = self
                .windows
                .get(index)
                .is_some_and(|window| window.state.view == view);
            index += usize::from(still_there);
        }
        Ok(())
    }

    /// Shows windows, serves timers, asks for frames and returns when to wake up again.
    fn turn(&mut self, event_loop: &ActiveEventLoop) -> Result<(), ShellError> {
        self.shared.counters.0.turns.fetch_add(1, Ordering::Relaxed);
        // The next frame takes in the events, and until then the engine does not wake the loop.
        if let Some(since) = self.engine_waits
            && (since.elapsed() >= ENGINE_WAITS || !self.windows.iter().any(AppWindow::wants_frame))
        {
            let _step = bench::start::step("engine events");
            self.engine_events();
        }
        self.serve_requests(event_loop)?;
        for index in 0..self.windows.len() {
            self.turn_window(event_loop, index)?;
            if event_loop.exiting() {
                return Ok(());
            }
        }
        let following = bench::start::step("system");
        self.system.follow(&mut self.windows, &self.shared.sink);
        drop(following);
        let now = Instant::now();
        let drawing = self.windows.iter().any(AppWindow::wants_frame);
        let mut next = self.windows.iter().filter_map(|w| w.timers.next()).min();
        if let Some(gpu) = &self.shared.gpu
            && let Some(pool) = &gpu.pool
        {
            // Decoders wait for staging memory even when no window can be drawn.
            if self.shared.uploads && !drawing {
                self.startup.mailbox.records_uploads();
                let mut encoder = gpu
                    .context
                    .device
                    .create_command_encoder(&fm_gpu::wgpu::CommandEncoderDescriptor::default());
                self.shared.uploads = pool.record(&gpu.context, &mut encoder, u64::MAX);
                gpu.context.queue.submit([encoder.finish()]);
                pool.submitted(&gpu.context);
            }
            next = next.into_iter().chain(pool.idle(now)).min();
        }
        let engine = self.engine_waits.map(|since| since + ENGINE_WAITS);
        let next = next.into_iter().chain(engine).min();
        event_loop.set_control_flow(match next {
            Some(at) => ControlFlow::WaitUntil(at),
            None => ControlFlow::Wait,
        });
        if self.finished && !drawing {
            self.update_menu();
        }
        Ok(())
    }

    /// Only macOS has a menu bar. It follows the window that was used last.
    fn update_menu(&self) {
        let window = self.windows.iter().max_by_key(|window| window.last_used);
        if let Some(window) = window.filter(|_| cfg!(target_os = "macos")) {
            let cx = StateCx {
                engine: &self.shared.engine,
                window: &window.state,
            };
            fm_platform::set_menu(&menu::items(&cx, &window.router.keymap()));
        }
    }

    fn turn_window(
        &mut self,
        event_loop: &ActiveEventLoop,
        index: usize,
    ) -> Result<(), ShellError> {
        let now = Instant::now();
        let window = &mut self.windows[index];
        window.timers.take_due(Timer::Retry, now);
        window.timers.take_due(Timer::Linger, now);
        if window.timers.take_due(Timer::Ui, now) {
            window.state.dirty |= Dirty::CHROME;
        }
        if window.timers.take_due(Timer::Media, now) || window.timers.take_due(Timer::Viewer, now) {
            window.state.dirty |= Dirty::MEDIA;
        }
        if window.timers.take_due(Timer::Input, now) {
            window.tick(&self.shared.engine);
        }
        if window.timers.take_due(Timer::Release, now) {
            window.release_layers();
        }
        let taking = bench::start::step("take layers");
        self.take_early_layers(index);
        drop(taking);
        let window = &mut self.windows[index];
        window.waits = window.first && !matches!(self.early, Early::None);
        let ready = window.screen.is_some()
            && !window.waits
            && (!window.first || self.startup.progress() != Presented::Canvas);
        if !window.shown && (window.timers.take_due(Timer::Show, now) || ready) {
            self.show(event_loop, index)?;
        }
        self.build_layers(index)?;
        #[cfg(feature = "automation")]
        if self.windows[index].timers.take_due(Timer::Script, now) {
            self.step_script(event_loop);
        }
        #[cfg(feature = "video")]
        {
            // Music goes on in a window that nobody sees.
            let window = &mut self.windows[index];
            if window.state.dirty.contains(Dirty::MEDIA) && !window.wants_frame() {
                viewer::queue::unseen(&mut window.state, &self.shared.engine);
            }
        }
        let window = &self.windows[index];
        if window.wants_frame() {
            window.window.request_redraw();
        }
        Ok(())
    }

    fn show(&mut self, event_loop: &ActiveEventLoop, index: usize) -> Result<(), ShellError> {
        // Hidden windows get no `RedrawRequested` on Windows, so the first frame is drawn here.
        let drawn = self.draw(event_loop, index)?;
        let window = &mut self.windows[index];
        let paint = |window: &AppWindow| fm_platform::paint_canvas(&window.window, window.canvas());
        if !drawn {
            paint(window);
        }
        // Hidden windows appear here. A window that stays cloaked would be lost.
        if !window.cloaked || !fm_platform::cloak(&window.window, false) {
            appear(window);
        }
        window.shown = true;
        Timeline::global().mark(Mark::Shown);
        window.timers.clear(Timer::Show);
        if !drawn {
            // Some systems have no swapchain image for a hidden window. Now they have.
            window.retry_now();
            paint(window);
        }
        Ok(())
    }

    /// Gives the first window what was made before it had a surface.
    fn take_early_layers(&mut self, index: usize) {
        let window = &mut self.windows[index];
        let Some(screen) = window.screen.as_ref().filter(|_| window.first) else {
            return;
        };
        let Early::Ready(layers) = &self.early else {
            return;
        };
        if layers.format != screen.surface.format() || window.compositor.is_some() {
            self.early = Early::None;
            return;
        }
        // They are on their way.
        let Some(ctx) = self.fonts.take() else { return };
        install_fonts(&ctx, FontStage::All);
        if let Early::Ready(mut layers) = std::mem::replace(&mut self.early, Early::None) {
            layers.ctx = Some(ctx);
            window.attach_layers(&self.shared, &self.startup.mailbox, *layers);
            Timeline::global().mark(Mark::LayersReady);
        }
    }

    /// Starts the later pipelines after the first picture, so that they do not delay it.
    fn build_layers(&mut self, index: usize) -> Result<(), ShellError> {
        let window = &mut self.windows[index];
        let (Some(gpu), Some(screen)) = (&self.shared.gpu, &window.screen) else {
            return Ok(());
        };
        if !self.finished
            || self.options.exit_after_first_frame
            || window.compositor.is_some()
            || window.layers_asked
            || window.first && !matches!(self.early, Early::None)
        {
            return Ok(());
        }
        // Later windows have no context that is ready.
        let ctx = window.ui.is_none().then(|| self.fonts.take());
        window.layers_asked = true;
        self.threads.retain(|thread| !thread.is_finished());
        self.threads.push(build_layers(
            self.startup.mailbox.clone(),
            window.window.id(),
            gpu,
            screen.surface.format(),
            ctx,
            window.theme.clone(),
        )?);
        Ok(())
    }

    /// Draws a frame and decides what follows. Returns whether one was presented.
    fn draw(&mut self, event_loop: &ActiveEventLoop, index: usize) -> Result<bool, ShellError> {
        self.engine_events();
        let window = &mut self.windows[index];
        if window.waits {
            return Ok(false);
        }
        // A file that came while the program started is in the first frame, which then ends this.
        let was_first = window.first;
        let presented = window.draw(&mut self.shared, &mut self.startup);
        match presented {
            Presented::Busy | Presented::Occluded => {
                let first = match presented {
                    Presented::Occluded => RETRY_OCCLUDED_AFTER,
                    _ => RETRY_AFTER,
                };
                let after = first.saturating_mul(1 << window.busy.min(8));
                window.busy += 1;
                let at = Instant::now() + after.min(RETRY_AT_MOST);
                window.timers.set(Timer::Retry, at);
                Ok(false)
            }
            Presented::Held | Presented::NotReady => Ok(false),
            Presented::Lost => {
                self.device_lost()?;
                Ok(false)
            }
            Presented::Canvas | Presented::Preview | Presented::Picture => {
                self.shared
                    .counters
                    .0
                    .frames
                    .fetch_add(1, Ordering::Relaxed);
                window.drawn = true;
                window.finished |= presented == Presented::Picture;
                if was_first {
                    self.pictured |= presented != Presented::Canvas;
                    self.after_picture(event_loop, presented == Presented::Picture)?;
                }
                if bench::start::is_on()
                    && let Some(gpu) = &self.shared.gpu
                {
                    bench::start::follow_gpu(&gpu.context);
                }
                #[cfg(feature = "automation")]
                if index == 0 && self.finished {
                    self.step_script(event_loop);
                }
                Ok(true)
            }
        }
    }

    fn after_picture(
        &mut self,
        event_loop: &ActiveEventLoop,
        is_final: bool,
    ) -> Result<(), ShellError> {
        if self.pictured {
            Timeline::global().mark(Mark::FirstPresent);
        }
        if !is_final || self.finished {
            return Ok(());
        }
        self.finished = true;
        Timeline::global().mark(Mark::SharpPresent);
        self.startup.mailbox.started();
        if let Some(path) = self.options.timing_json.take() {
            fs::write(path, Timeline::global().to_json()).map_err(ShellError::Timing)?;
        }
        if self.options.exit_after_first_frame {
            self.quit(event_loop);
            return Ok(());
        }
        // Without a picture nothing else makes the pool, and the engine waits for it.
        if !self.startup.has_picture() {
            self.startup.forget();
        }
        // The listing of the folder waits until the picture is there.
        let files = std::mem::take(&mut self.startup.files);
        self.send_open(0, &files, self.startup.is_folder);
        self.startup.files = files;
        Ok(())
    }

    #[cfg(feature = "automation")]
    fn step_script(&mut self, event_loop: &ActiveEventLoop) {
        let (Some(script), Some(window)) = (&mut self.script, self.windows.first_mut()) else {
            return;
        };
        let now = Instant::now();
        if window.compositor.is_none() || window.ui.is_none() {
            // Nothing can be seen or clicked before that.
            window.timers.set(Timer::Script, now + LAYERS);
            return;
        }
        match script.next(&window.state, &self.shared.engine, now) {
            ScriptStep::Run(command) => {
                let outcome = window.run(&self.shared.engine, vec![command], now);
                script.ran(outcome);
                // The next step comes also when the command changed nothing.
                window.timers.set(Timer::Script, now);
            }
            ScriptStep::Input(events) => {
                for event in &events {
                    window.event(&self.shared.engine, event);
                }
                window.timers.set(Timer::Script, now);
            }
            ScriptStep::Chord(chord) => {
                window.press_chord(&self.shared.engine, chord, now);
                window.timers.set(Timer::Script, now);
            }
            ScriptStep::Type(events) => {
                window.type_events(events);
                window.timers.set(Timer::Script, now);
            }
            ScriptStep::Shot(file) => {
                window.timers.set(Timer::Script, now);
                if let Err(error) = window.shoot(&self.shared, &file) {
                    self.result = Err(ShellError::Script(error));
                    self.quit(event_loop);
                }
            }
            ScriptStep::Speed(speed) => {
                window.clock.speed = speed;
                window.timers.set(Timer::Script, now);
            }
            ScriptStep::Open(path) => {
                window.timers.set(Timer::Script, now);
                self.send_open(0, std::slice::from_ref(&path), path.is_dir());
            }
            ScriptStep::Send(command) => {
                // No timer, so that nothing but the command wakes the loop.
                let mailbox = self.startup.mailbox.clone();
                let sent = spawn("script", move || {
                    std::thread::sleep(SEND_AFTER);
                    mailbox.send(Message::Platform(PlatformEvent::Menu(command)));
                });
                self.check(event_loop, sent.map(|_| ()));
            }
            ScriptStep::Wait(until) => window.timers.put(Timer::Script, until),
            ScriptStep::End(result) => {
                self.script = None;
                if result.is_err() || self.options.frame_log {
                    eprint!("The last frames:\n{}", window.log.last(FRAMES));
                }
                if let Err(error) = result {
                    self.result = Err(ShellError::Script(error));
                }
                self.quit(event_loop);
            }
        }
    }

    fn woken(&mut self, event_loop: &ActiveEventLoop) -> Result<(), ShellError> {
        // Before the mailbox is read, so that work finished meanwhile wakes the loop again.
        let what = self.pending.swap(0, Ordering::AcqRel);
        if self.windows.is_empty() {
            return Ok(());
        }
        if what & WAKE_MEDIA != 0 {
            self.dirty_all(Dirty::MEDIA);
        }
        if what & WAKE_LOST != 0 {
            self.device_lost()?;
        }
        if what & WAKE_OPEN != 0 {
            let from = Origin::System;
            self.open_window(event_loop, Mode::Viewer { from }, None)?;
        }
        if what & WAKE_CLOSE != 0 {
            self.close_window(event_loop, self.windows.len() - 1);
        }
        self.receive(event_loop)
    }

    fn check(&mut self, event_loop: &ActiveEventLoop, result: Result<(), ShellError>) {
        if let Err(error) = result {
            tracing::error!(%error, "the event loop ends");
            // The first error is the cause.
            if self.result.is_ok() {
                self.result = Err(error);
            }
            self.quit(event_loop);
        }
    }
}

/// Makes a window visible for the system, with the size that it had in the last run.
fn appear(window: &mut AppWindow) {
    if std::mem::take(&mut window.maximize) {
        window.window.set_maximized(true);
    }
    let fills_screen = window.first && was_full_screen();
    // macOS moves a window to a space of its own only when it is there.
    if fills_screen && !cfg!(target_os = "macos") {
        window.set_full_screen(true);
    }
    let showing = bench::start::step("set_visible");
    window.window.set_visible(true);
    drop(showing);
    if fills_screen && cfg!(target_os = "macos") {
        window.set_full_screen(true);
    }
}

impl ApplicationHandler<Wake> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.windows.is_empty() && !event_loop.exiting() {
            let from = Origin::System;
            let opened = self
                .open_window(event_loop, Mode::Viewer { from }, None)
                // Threads may have finished before there was a window.
                .and_then(|_| self.receive(event_loop));
            self.check(event_loop, opened);
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, _: Wake) {
        if !event_loop.exiting() {
            let result = self.woken(event_loop);
            self.check(event_loop, result);
            // Windows leaves out `about_to_wait` while the user moves a window.
            for window in self.windows.iter().filter(|window| window.wants_frame()) {
                window.window.request_redraw();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let Some(index) = self.windows.iter().position(|w| w.window.id() == id) else {
            return;
        };
        if event_loop.exiting() {
            return;
        }
        let window = &mut self.windows[index];
        match &event {
            WindowEvent::CloseRequested => {
                if self.may_close(index) {
                    self.close_window(event_loop, index);
                }
                return;
            }
            WindowEvent::RedrawRequested => {
                if window.shown {
                    let result = self.draw(event_loop, index).map(|drawn| {
                        if !drawn
                            && let Some(window) = self.windows.get(index)
                            && !window.drawn
                        {
                            fm_platform::paint_canvas(&window.window, window.canvas());
                        }
                    });
                    self.check(event_loop, result);
                }
                return;
            }
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                if let Some(screen) = &mut window.screen {
                    screen.release();
                }
                window.resized = true;
                let is_full = window.window.fullscreen().is_some();
                follow_full_screen(&mut window.state, is_full, Instant::now());
                window.retry_now();
                window.monitor_changed = true;
                window.state.dirty |= Dirty::GEOMETRY;
                if window.wants_frame() {
                    window.window.request_redraw();
                }
            }
            WindowEvent::Occluded(occluded) => {
                window.occluded = *occluded;
                if !occluded {
                    window.retry_now();
                    window.state.dirty |= Dirty::DISPLAY;
                }
            }
            WindowEvent::Focused(true) => {
                self.uses += 1;
                window.last_used = self.uses;
                if let Some(config) = &self.config {
                    config.reload.look(&self.startup.mailbox);
                }
            }
            _ => {}
        }
        if !matches!(event, WindowEvent::Resized(_)) {
            window.event(&self.shared.engine, &event);
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if !event_loop.exiting() {
            let _step = bench::start::step("turn");
            let result = self.turn(event_loop);
            self.check(event_loop, result);
            if event_loop.exiting() {
                // On Windows winit still sleeps after this, until a message or the next timer.
                event_loop.set_control_flow(ControlFlow::Poll);
            }
        }
    }
}

/// Remembers place, size and full screen for the next start.
fn keep_window(window: &AppWindow) {
    window.keep_place();
    if window.shown && window.state.settings.is_on("general.remember_windows") {
        let on = window.state.full_screen;
        keep::change(|state| state.full_screen = Some(on));
    }
}

/// The system can take a window into full screen and out of it without a command, for example with
/// the green button of macOS. winit does not hear of it on X11.
fn follow_full_screen(state: &mut WindowState, is_full: bool, now: Instant) {
    if state.full_screen != is_full {
        state.full_screen = is_full;
        state.viewer.name_shown(now);
        state.dirty |= Dirty::DISPLAY;
    }
}

/// The pointer is where the system keeps its movements for itself, or has left the window there. To
/// the panels it is like any other place in the window.
fn follow_strip_pointer(state: &mut WindowState, at: Option<[f32; 2]>, scale: f32, now: Instant) {
    let is_seen = match at {
        Some(at) => state.viewer.pointer_moved(at, scale, now),
        None => {
            state.viewer.pointer_left();
            !state.viewer.options.strip || state.viewer.panels.notices(None, scale)
        }
    };
    if is_seen {
        state.dirty |= Dirty::MEDIA;
    }
}

/// The settings that the engine follows while it runs.
fn follow(engine: &Engine, settings: &Settings) {
    log::follow(settings);
    let browser = &settings.browser;
    engine.send(EngineCommand::Watch(browser.watch));
    engine.set_folder_thumbs(browser.folder_thumbnails, browser.folder_thumbnails_remote);
    engine.set_index_rules(ahead::rules(settings));
    engine.set_thumb_kinds(ThumbKinds {
        pictures: settings.is_on("browser.thumbs_pictures"),
        films: settings.is_on("browser.thumbs_video"),
        songs: settings.is_on("browser.thumbs_audio"),
        models: settings.is_on("browser.thumbs_models"),
        documents: settings.is_on("browser.thumbs_documents"),
    });
}

/// Decides what follows the loss of a device: 02 section 2.
#[derive(Debug, Default)]
struct Losses {
    times: Vec<Instant>,
    misfit: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Recovery {
    Reopen,
    Software,
    GiveUp,
}

impl Losses {
    const WINDOW: Duration = Duration::from_secs(60);

    fn next(&mut self, now: Instant) -> Recovery {
        self.times.retain(|at| now - *at < Self::WINDOW);
        self.times.push(now);
        match self.times.len() {
            0..3 => Recovery::Reopen,
            3..6 => Recovery::Software,
            _ => Recovery::GiveUp,
        }
    }

    /// Looking for another adapter helps once, or it never does.
    fn is_first_misfit(&mut self) -> bool {
        !std::mem::replace(&mut self.misfit, true)
    }
}

#[cfg(test)]
mod tests {
    use fm_motion::{MotionMode, Step};
    use fm_ui::edge::Side;

    use super::*;

    fn viewer() -> WindowState {
        let from = Origin::System;
        WindowState::new(ViewId(0), Mode::Viewer { from })
    }

    #[test]
    fn full_screen_follows_the_system() {
        let mut window = viewer();
        for on in [true, false] {
            window.dirty = Dirty::empty();
            follow_full_screen(&mut window, on, Instant::now());
            assert_eq!(window.full_screen, on);
            assert!(window.dirty.contains(Dirty::DISPLAY));
        }
        window.dirty = Dirty::empty();
        follow_full_screen(&mut window, false, Instant::now());
        assert!(window.dirty.is_empty(), "nothing has changed");
    }

    /// The filmstrip hangs below the title strip, where the system takes the pointer.
    #[test]
    fn a_filmstrip_stays_while_the_pointer_is_in_the_strip_above_it() {
        let mut window = viewer();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let frame = |window: &mut WindowState, ms| {
            let step = Step {
                dt: 0.016,
                mode: MotionMode::Off,
            };
            viewer::edges::step(window, [1200.0, 800.0], 1.0, step, at(ms));
            window.viewer.panels.edges.is_open(Side::Top)
        };
        frame(&mut window, 0);
        window.viewer.pointer_moved([600.0, 40.0], 1.0, at(10));
        frame(&mut window, 10);
        assert!(frame(&mut window, 1000), "the pointer has called it");
        // What Windows sends on the way up.
        window.viewer.pointer_left();
        follow_strip_pointer(&mut window, Some([600.0, 20.0]), 1.0, at(1100));
        frame(&mut window, 1100);
        assert!(frame(&mut window, 3000));
        follow_strip_pointer(&mut window, None, 1.0, at(3100));
        frame(&mut window, 3100);
        assert!(!frame(&mut window, 3500), "it is out of the window");
    }

    #[test]
    fn three_losses_in_a_minute_lead_to_software() {
        let mut losses = Losses::default();
        let start = Instant::now();
        let mut at = |seconds| losses.next(start + Duration::from_secs(seconds));
        assert_eq!(at(0), Recovery::Reopen);
        assert_eq!(at(10), Recovery::Reopen);
        assert_eq!(at(65), Recovery::Reopen);
        assert_eq!(at(66), Recovery::Software);
        assert_eq!(at(67), Recovery::Software);
        assert_eq!(at(200), Recovery::Reopen);
    }
}
