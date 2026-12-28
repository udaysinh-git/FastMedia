//! One window: its state, input, interface and the timers that wake it.

use fm_core::tune;
use std::sync::Arc;
use std::time::{Duration, Instant};

use fm_config::{Settings, ThemeChoice, WindowGeometry};
use fm_core::{Demand, ItemId, MediaKind, SetId, SurfaceKey, ViewId};
use fm_engine::{Engine, OpId};
use fm_gpu::Rect;
use fm_motion::MotionClock;
use fm_platform::{StripButton, WindowFrame};
use fm_scene::{Compositor, ThumbPainter};
use fm_ui::Theme;
use fm_ui::theme::{Density, ThemeKind};
use fm_ui::widgets::Notice;
use winit::dpi::{LogicalSize, PhysicalPosition};
use winit::event::{ElementState, MouseButton, TouchPhase, WindowEvent};
use winit::event_loop::ActiveEventLoop;
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::{Fullscreen, Window, WindowAttributes, WindowLevel};

use crate::browser;
use crate::commands::{self, Command, CommandCx, Contexts, Outcome, Request};
use crate::event_loop::{Shared, ShellError};
use crate::files;
use crate::host::EguiHost;
#[cfg(feature = "automation")]
use crate::input::Chord;
use crate::input::gesture::double_click;
use crate::input::{Heard, Keymap, Mods, RouteCx, Routed, Router};
use crate::media::{Handled, PointerKind, ViewCx};
use crate::present::{FrameLog, Screen};
use crate::redraw::{Dirty, Timer, Timers};
use crate::screen::{ScreenOut, StripEnds};
use crate::settings;
use crate::sidebar;
use crate::startup::{Config, Layers, Mailbox, Message, last_window};
use crate::state::{Layer, Mode, WindowState};
use crate::system;
use crate::transition::{self, Flying};
use crate::viewer::{self, canvas_region, strip_layout, tools};

/// The first window in logical pixels, when the monitor has room for it.
pub(crate) const SIZE: LogicalSize<f64> = LogicalSize::new(1200.0, 800.0);
const MIN_SIZE: LogicalSize<f64> = LogicalSize::new(480.0, 320.0);
/// Title bar, borders and task bar. winit does not know the work area of a monitor.
const RESERVED: LogicalSize<f64> = LogicalSize::new(16.0, 96.0);
/// So many pixels of a window have to be on a monitor for it to open there again.
const GRIP: i32 = 48;
/// When the monitor does not tell its refresh rate.
const REFRESH: Duration = Duration::from_micros(16_667);
/// Commands that start commands end here, so that two of them cannot call each other for ever.
const MAX_COMMANDS: usize = 64;

/// The fields are dropped in this order: the frame of the system first, the window last.
pub(crate) struct AppWindow {
    pub state: WindowState,
    pub router: Router,
    frame: Option<Box<dyn WindowFrame>>,
    pub ui: Option<Interface>,
    pub compositor: Option<Compositor>,
    pub thumbs: Option<ThumbPainter>,
    /// The revision of the thumbnails that the last pass could see, and those in the browser layer.
    pub painted: (u64, Vec<(SurfaceKey, Rect)>),
    /// The pipelines of `compositor` are being built.
    pub layers_asked: bool,
    pub screen: Option<Screen>,
    /// Of the last pass of egui.
    pub out: ScreenOut,
    /// The flight in the last frame.
    pub flying: Option<Flying>,
    pub timers: Timers,
    pub clock: MotionClock,
    pub refresh: Duration,
    /// The window may be on another monitor since the last frame.
    pub monitor_changed: bool,
    pub log: FrameLog,
    /// Arrival of the newest input that no frame shows yet.
    pub input: Option<Instant>,
    /// A resize has happened since the last frame.
    pub resized: bool,
    /// The swapchain queues a second frame, since this one missed too many.
    pub slow_queue: bool,
    /// Tries in a row that gave no swapchain image.
    pub busy: u32,
    pub demand: Option<Demand>,
    /// The wheel has moved on since the last frame. A fast one would jump over pictures.
    pub wheeled: bool,
    /// The open command whose answer belongs to this window.
    pub opening: Option<OpId>,
    /// Work for the event loop.
    pub requests: Vec<Request>,
    pub theme: Theme,
    /// Points of the interface per logical pixel.
    ui_scale: f32,
    title: String,
    /// Rises with every focus, over all windows.
    pub last_used: u64,
    pub shown: bool,
    pub occluded: bool,
    /// Shows the picture of `Startup`.
    pub first: bool,
    /// The interface comes in a moment, so an empty frame is not worth it. The next frame would
    /// also have to wait until the system has shown that one.
    pub waits: bool,
    /// A frame has been presented.
    pub drawn: bool,
    /// A frame with the final picture has been presented.
    pub finished: bool,
    /// What the frame has added to the size that was asked for, in physical pixels.
    grown: [f64; 2],
    /// To be maximized as soon as it is shown. Windows would show it at once.
    pub maximize: bool,
    pub window: Arc<Window>,
}

/// egui with the input of one window.
pub(crate) struct Interface {
    pub host: EguiHost,
    pub input: egui_winit::State,
    /// The pointer is over the interface.
    pub over: bool,
    /// Arrival of the newest press or release that no pass has seen.
    clicked: Option<Instant>,
}

impl AppWindow {
    /// Remembers place and size for the next start.
    pub fn keep_place(&self) {
        let window = &self.window;
        if !self.shown
            || !self.state.settings.is_on("general.remember_windows")
            || window.is_minimized() == Some(true)
            || window.fullscreen().is_some()
        {
            return;
        }
        let maximized = window.is_maximized();
        let scale = window.scale_factor();
        let inner = window.inner_size();
        let now = WindowGeometry {
            size: [
                (f64::from(inner.width) - self.grown[0]) / scale,
                (f64::from(inner.height) - self.grown[1]) / scale,
            ],
            position: window
                .outer_position()
                .ok()
                .map(|at| [f64::from(at.x) / scale, f64::from(at.y) / scale]),
            maximized,
            scale,
        };
        crate::keep::change(|state| {
            // A maximized window goes back to the size from before.
            let last = match state.viewer {
                Some(last) if maximized => WindowGeometry { maximized, ..last },
                _ if maximized => WindowGeometry {
                    size: SIZE.into(),
                    ..now
                },
                _ => now,
            };
            state.viewer = Some(last);
            state.browser = Some(last);
        });
    }

    /// Creates a hidden window.
    pub fn open(
        event_loop: &ActiveEventLoop,
        shared: &Shared,
        view: ViewId,
        mode: Mode,
        title: &str,
        activation: Option<String>,
    ) -> Result<Self, ShellError> {
        let monitor = event_loop
            .primary_monitor()
            .or_else(|| event_loop.available_monitors().next());
        let room = monitor.map(|monitor| monitor.size().to_logical(monitor.scale_factor()));
        let attributes = Window::default_attributes()
            .with_title(if title.is_empty() { "FastMedia" } else { title })
            .with_inner_size(room.map_or(SIZE, |room| fitting(SIZE, room)))
            .with_min_inner_size(MIN_SIZE)
            .with_visible(false);
        // Only the first one, so that the next does not hide it.
        let last = last_window().filter(|_| view == ViewId(0));
        let attributes = match last {
            Some(last) => placed(attributes, &last, event_loop),
            None => attributes,
        };
        // The desktop finds the icon by the name of the desktop file.
        #[cfg(target_os = "linux")]
        let attributes = winit::platform::wayland::WindowAttributesExtWayland::with_name(
            attributes,
            "io.github.udaysinh_git.FastMedia",
            "fastmedia",
        );
        let attributes = fm_platform::window_attributes(attributes, activation);
        let window = Arc::new(event_loop.create_window(attributes)?);
        let before = window.inner_size();
        let frame = match fm_platform::attach_frame(&window, &shared.sink) {
            Ok(frame) => Some(frame),
            Err(error) => {
                tracing::warn!(%error, "the window keeps the frame of the system");
                None
            }
        };
        let after = window.inner_size();
        let mut opened = Self {
            maximize: last.is_some_and(|last| last.maximized),
            grown: [
                f64::from(after.width) - f64::from(before.width),
                f64::from(after.height) - f64::from(before.height),
            ],
            state: WindowState::new(view, mode),
            router: Router::default(),
            frame,
            ui: None,
            compositor: None,
            thumbs: None,
            painted: Default::default(),
            layers_asked: false,
            screen: None,
            out: ScreenOut::default(),
            flying: None,
            timers: Timers::default(),
            clock: MotionClock::new(REFRESH),
            refresh: REFRESH,
            monitor_changed: true,
            log: FrameLog::default(),
            input: None,
            resized: false,
            slow_queue: false,
            busy: 0,
            demand: None,
            wheeled: false,
            opening: None,
            requests: Vec::new(),
            theme: theme(&window, &Settings::default()),
            ui_scale: 1.0,
            title: String::new(),
            last_used: 0,
            shown: false,
            occluded: false,
            first: false,
            waits: false,
            drawn: false,
            finished: false,
            window,
        };
        opened.state.viewer.title = title.to_owned();
        {
            let waker = shared.waker.clone();
            opened.state.viewer.wake = Some(Arc::new(move || waker.media()));
        }
        #[cfg(feature = "video")]
        {
            let waker = shared.waker.clone();
            opened.state.viewer.film.set_wake(move || waker.media());
        }
        #[cfg(feature = "model3d")]
        {
            let waker = shared.waker.clone();
            opened.state.viewer.model.set_wake(move || waker.media());
        }
        {
            let waker = shared.waker.clone();
            opened.state.viewer.info.set_wake(move || waker.media());
        }
        opened.set_frame_theme();
        opened.set_first_strip();
        Ok(opened)
    }

    pub fn canvas(&self) -> [u8; 3] {
        let options = &self.state.viewer.options;
        options.canvas_color(self.state.full_screen, &self.theme)
    }

    /// A page or the palette lies over the picture and the grid.
    fn is_covered(&self) -> bool {
        self.state.page.is_open() || self.state.palette.is_open()
    }

    /// Input of a script, straight to the interface.
    #[cfg(feature = "automation")]
    pub fn type_events(&mut self, events: Vec<egui::Event>) {
        if let Some(ui) = &mut self.ui {
            ui.input.egui_input_mut().events.extend(events);
            self.state.dirty |= Dirty::CHROME;
        }
    }

    /// The settings were changed on their page or in their file. The keys have a file of their own.
    pub fn settings_changed(&mut self, settings: &Settings) {
        let old = std::mem::replace(&mut self.state.settings, Arc::new(settings.clone()));
        let (looks, before) = (&settings.appearance, &old.appearance);
        self.state.viewer.configure(settings, Some(&old));
        self.set_clicks();
        if (looks.motion, looks.motion_speed) != (before.motion, before.motion_speed) {
            self.set_motion(settings);
        }
        if looks.ui_scale != before.ui_scale {
            self.set_ui_scale(looks.ui_scale);
        }
        let is_same = |key| settings.text(key) == old.text(key);
        if looks.theme != before.theme
            || ![
                "appearance.contrast",
                "appearance.accent",
                "appearance.density",
            ]
            .into_iter()
            .all(is_same)
        {
            self.set_theme();
        }
        self.state.dirty |= Dirty::UI | Dirty::MEDIA;
    }

    fn set_motion(&mut self, settings: &Settings) {
        self.clock.speed = settings.appearance.motion_speed;
        self.clock.mode = settings::motion(settings);
    }

    /// The grid takes its clicks from egui, whose own time is shorter than that of the systems.
    fn set_clicks(&self) {
        if let Some(ui) = &self.ui {
            ui.host.set_double_click(double_click());
        }
    }

    fn set_ui_scale(&mut self, scale: f32) {
        self.ui_scale = scale;
        if let Some(ui) = &self.ui {
            ui.host.ctx().set_zoom_factor(scale);
        }
    }

    /// Takes over the settings and the keys of the user.
    pub fn configure(&mut self, config: &Config) {
        let settings = &config.settings;
        self.state.viewer.configure(settings, None);
        self.set_clicks();
        self.state.settings = Arc::new(settings.clone());
        browser::take_usual(&mut self.state);
        self.router.set_keymap(config.keymap.clone());
        self.set_motion(settings);
        self.set_ui_scale(settings.appearance.ui_scale);
        self.set_theme();
        self.state.dirty |= Dirty::all() - Dirty::FLIGHT;
    }

    fn set_theme(&mut self) {
        self.theme = theme(&self.window, &self.state.settings);
        self.set_frame_theme();
        if let Some(ui) = &self.ui {
            self.theme.apply(ui.host.ctx());
        }
        self.state.dirty |= Dirty::DISPLAY;
    }

    pub fn strip_ends(&self) -> StripEnds {
        let Some(frame) = &self.frame else {
            return StripEnds {
                system_buttons: true,
                ..StripEnds::default()
            };
        };
        StripEnds {
            system_buttons: !frame.draws_buttons(),
            buttons_on_left: frame.buttons_on_left(),
            insets: frame.insets(),
        }
    }

    /// The window can be moved and closed before egui has drawn the strip.
    pub fn set_first_strip(&mut self) {
        if self.ui.is_none() {
            let width = self.window.inner_size().width as f32;
            self.out.strip = strip_layout(width, self.scale(), self.strip_ends());
            self.set_strip();
        }
    }

    /// Shows the name of the item in the title of the system.
    pub fn set_title(&mut self) {
        let title = &self.state.viewer.title;
        if *title != self.title {
            self.title.clone_from(title);
            self.window.set_title(title);
        }
    }

    /// Hands the strip of the last pass to the system, which needs it for its hit test.
    pub fn set_strip(&mut self) {
        if let Some(frame) = &mut self.frame {
            frame.set_strip(&self.out.strip);
        }
    }

    fn set_frame_theme(&mut self) {
        if let Some(frame) = &mut self.frame {
            frame.set_dark(self.theme.kind != ThemeKind::Light);
        }
    }

    /// The browser fills the window, or lies behind the short viewer.
    pub fn shows_browser(&self) -> bool {
        matches!(self.state.mode, Mode::Browser | Mode::Look)
    }

    /// The same, or a picture flies between it and the viewer.
    pub fn sees_browser(&self) -> bool {
        self.shows_browser() || self.state.flights.is_active()
    }

    /// Area of the media in physical pixels.
    pub fn viewport(&self) -> Rect {
        let size = self.window.inner_size();
        let size = [size.width as f32, size.height as f32];
        canvas_region(&self.state, size, self.scale())
    }

    /// Physical pixels per point of the interface.
    pub fn scale(&self) -> f32 {
        self.window.scale_factor() as f32 * self.ui_scale
    }

    fn contexts(&self) -> Contexts {
        if self.state.palette.is_open() {
            return Contexts::EVERYWHERE;
        }
        self.contexts_below()
    }

    /// Those of the screen, also while the palette is open.
    pub fn contexts_below(&self) -> Contexts {
        if self.state.page.is_open() {
            // No arrow and no letter turns the picture below.
            return Contexts::EVERYWHERE;
        }
        let mode = match self.state.mode {
            Mode::Browser => Contexts::BROWSER,
            Mode::Viewer { .. } | Mode::Look => Contexts::VIEWER,
        };
        let view = self.state.viewer.view.as_ref();
        // Until the first item is there, the keys behave as they do for a picture.
        let empty = match self.state.mode {
            Mode::Browser => Contexts::empty(),
            Mode::Viewer { .. } | Mode::Look => Contexts::IMAGE,
        };
        mode | Contexts::EVERYWHERE
            | viewer::contexts(&self.state)
            | view
                .filter(|_| self.state.mode != Mode::Browser)
                .map_or(empty, |view| view.contexts())
    }

    /// The later pipelines are ready.
    pub fn attach_layers(&mut self, shared: &Shared, mailbox: &Arc<Mailbox>, layers: Layers) {
        self.layers_asked = false;
        let Some(gpu) = &shared.gpu else { return };
        // They belong to a device that was lost in the meantime.
        if layers.generation != gpu.context.generation {
            return;
        }
        if self.ui.is_none()
            && let Some(ctx) = layers.ctx
        {
            ctx.set_zoom_factor(self.ui_scale);
            let ui = Interface::new(&self.window, ctx, &self.theme);
            let (mailbox, id) = (mailbox.clone(), self.window.id());
            ui.host
                .on_repaint(move || mailbox.send(Message::Repaint(id)));
            self.ui = Some(ui);
            // The settings came before the interface.
            self.set_clicks();
        }
        let Some(ui) = &mut self.ui else { return };
        ui.input
            .set_max_texture_side(gpu.context.caps.max_texture_2d as usize);
        ui.host.attach(&gpu.context, layers.renderers);
        self.compositor = Some(layers.compositor);
        self.thumbs = Some(layers.thumbs);
        self.state.viewer.canvas = Some(layers.canvas);
        self.state.dirty |= Dirty::UI;
    }

    /// Drops everything that belongs to the device.
    pub fn device_lost(&mut self) {
        self.state.viewer.view = None;
        self.state.viewer.canvas = None;
        self.state.viewer.panels.device_lost();
        self.state.flights.device_lost();
        self.flying = None;
        #[cfg(feature = "video")]
        self.state.viewer.film.device_lost();
        #[cfg(feature = "model3d")]
        self.state.viewer.model.device_lost();
        self.compositor = None;
        self.thumbs = None;
        self.layers_asked = false;
        self.screen = None;
        if let Some(ui) = &mut self.ui {
            ui.host.detach();
        }
        self.state.dirty = Dirty::all();
    }

    /// Everything but redraw, resize and close, which belong to the loop.
    pub fn event(&mut self, engine: &Engine, event: &WindowEvent) {
        if let Some(frame) = &mut self.frame
            && frame.event(&self.window, event)
        {
            return;
        }
        if system::has_come(event) {
            return;
        }
        let now = Instant::now();
        match event {
            WindowEvent::ThemeChanged(_) => self.set_theme(),
            WindowEvent::Moved(_) => self.monitor_changed = true,
            WindowEvent::Focused(true) => {
                self.monitor_changed = true;
                files::look_at_clipboard(&mut self.state);
                if !cfg!(windows) {
                    crate::places::look_again();
                }
                // The user may come back from the settings of the system.
                self.clock.mode = settings::motion(&self.state.settings);
                if theme(&self.window, &self.state.settings).kind != self.theme.kind {
                    self.set_theme();
                }
            }
            WindowEvent::HoveredFile(_) | WindowEvent::HoveredFileCancelled => {
                self.state.drop_waits = matches!(event, WindowEvent::HoveredFile(_));
                self.state.dirty |= Dirty::CHROME;
            }
            WindowEvent::DroppedFile(path) => {
                self.state.drop_waits = false;
                self.state.places.drop_file(path.clone());
                self.state.dirty |= Dirty::CHROME | Dirty::BROWSER;
            }
            WindowEvent::KeyboardInput { .. }
            | WindowEvent::MouseInput { .. }
            | WindowEvent::MouseWheel { .. }
            | WindowEvent::CursorMoved { .. }
            | WindowEvent::PinchGesture { .. } => {
                self.input = Some(now);
                // A covered window that is used is not covered any more.
                self.retry_now();
            }
            _ => {}
        }
        let is_cut = matches!(
            event,
            WindowEvent::Moved(_)
                | WindowEvent::ScaleFactorChanged { .. }
                | WindowEvent::Occluded(true)
        );
        if is_cut && self.state.flights.finish() {
            self.state.dirty = Dirty::all();
        }
        match event {
            WindowEvent::CursorMoved { position, .. } => {
                let at = [position.x as f32, position.y as f32];
                let scale = self.scale();
                if self.state.viewer.pointer_moved(at, scale, now) {
                    self.state.dirty |= Dirty::MEDIA;
                }
            }
            WindowEvent::MouseInput { state, .. } => {
                let panels = &mut self.state.viewer.panels;
                panels.press(*state == ElementState::Pressed);
            }
            WindowEvent::CursorLeft { .. } => {
                self.state.viewer.pointer_left();
                let scale = self.scale();
                let is_seen = self.state.viewer.panels.notices(None, scale);
                if !self.state.viewer.options.strip || is_seen {
                    self.state.dirty |= Dirty::MEDIA;
                }
            }
            _ => {}
        }
        if self.listen(event) {
            return;
        }
        if let WindowEvent::Touch(touch) = event
            && touch.phase == TouchPhase::Started
        {
            // A finger comes without a movement before it.
            let browser = self.shows_browser() || self.is_covered();
            if let Some(ui) = &mut self.ui {
                ui.over = ui.is_at(touch.location, browser);
            }
        }
        let is_key = matches!(event, WindowEvent::KeyboardInput { .. });
        let asks = is_key && (self.state.places.asks() || self.state.files.asks());
        let on_page = self.is_covered();
        let held = self.router.modifiers();
        let wants_keys = asks
            || self.state.page.listens()
            || self
                .ui
                .as_ref()
                .is_some_and(|ui| ui.wants(event, on_page, held));
        let routed = self.route(now, wants_keys, |router, cx| router.route(event, cx));
        // egui needs these for its own records, whoever acts on them.
        let record = matches!(
            event,
            WindowEvent::ModifiersChanged(_)
                | WindowEvent::Focused(_)
                | WindowEvent::ThemeChanged(_)
                | WindowEvent::ScaleFactorChanged { .. }
                | WindowEvent::CursorLeft { .. }
        );
        if record || routed.to_egui {
            self.feed(event);
        }
        self.serve(engine, routed, now);
    }

    /// Hands a key to the field that waits for one, which knows media keys, the number pad and the
    /// Windows key only from here. Returns whether nobody else may have the event.
    fn listen(&mut self, event: &WindowEvent) -> bool {
        if !self.state.page.listens() {
            return false;
        }
        let heard = match event {
            WindowEvent::KeyboardInput {
                event,
                is_synthetic: false,
                ..
            } => self.router.hear(event),
            // In the dialog they have to be pressed inside the box, which egui knows.
            WindowEvent::MouseInput { state, button, .. }
                if state.is_pressed()
                    && *button != MouseButton::Left
                    && self.state.page.hears_mouse() =>
            {
                Heard::button(*button, Mods::new(self.router.modifiers()))
            }
            _ => return false,
        };
        if let Some(heard) = heard {
            self.state.page.hear(heard);
            self.state.dirty |= Dirty::CHROME;
        }
        true
    }

    /// The user has other keys now.
    pub fn set_keymap(&mut self, keymap: Arc<Keymap>) {
        self.router.set_keymap(keymap);
        self.state.dirty |= Dirty::CHROME | Dirty::MEDIA;
    }

    /// Runs what a key means, for a script.
    #[cfg(feature = "automation")]
    pub fn press_chord(&mut self, engine: &Engine, chord: Chord, now: Instant) {
        let contexts = self.contexts();
        let command = self.router.meaning(chord, contexts);
        self.run(engine, command.into_iter().collect(), now);
    }

    /// The time the router has asked for has come.
    pub fn tick(&mut self, engine: &Engine) {
        let now = Instant::now();
        let routed = self.route(now, false, Router::tick);
        self.serve(engine, routed, now);
    }

    fn route(
        &mut self,
        now: Instant,
        egui_wants_keys: bool,
        ask: impl FnOnce(&mut Router, &RouteCx<'_>) -> Routed,
    ) -> Routed {
        let browser = self.shows_browser() || self.is_covered();
        let cx = RouteCx {
            contexts: self.contexts(),
            regions: &self.out.regions,
            egui_wants_keys,
            egui_wants_pointer: self
                .ui
                .as_ref()
                .is_some_and(|ui| browser || ui.over || ui.host.is_active()),
            scale: self.window.scale_factor() as f32,
            now,
        };
        let routed = ask(&mut self.router, &cx);
        self.timers.put(Timer::Input, self.router.deadline());
        routed
    }

    fn serve(&mut self, engine: &Engine, routed: Routed, now: Instant) {
        for event in &routed.pointer {
            if self.is_covered() {
                if event.kind == PointerKind::Click(MouseButton::Back) {
                    self.run(engine, vec![Command::new("window.back")], now);
                }
                continue;
            }
            let mut commands = Vec::new();
            let (viewport, scale) = (self.viewport(), self.scale());
            let in_browser = self.shows_browser();
            let height = self.window.inner_size().height as f32;
            let is_flight =
                transition::pointer(&mut self.state, engine, event, height, &mut commands);
            let mut cx = ViewCx {
                engine,
                viewport,
                scale,
                now,
                dirty: &mut self.state.dirty,
                commands: &mut commands,
            };
            let viewer = &mut self.state.viewer;
            let is_tool = self.state.layers.contains(&Layer::Tool);
            let handled = match &mut viewer.view {
                _ if is_flight => Handled::Yes,
                _ if in_browser => Handled::No,
                _ if is_tool
                    && tools::pointer(&mut viewer.parts.tools, event, &mut cx) == Handled::Yes =>
                {
                    Handled::Yes
                }
                Some(view) => view.pointer(event, &mut cx),
                None => Handled::No,
            };
            if handled == Handled::No && !in_browser && self.moves_window(event.kind) {
                // The system takes the pointer until the button is up.
                match self.window.drag_window() {
                    Ok(()) => {
                        self.router.forget_presses();
                        self.state.viewer.panels.press(false);
                    }
                    Err(error) => tracing::debug!(%error, "the film does not move the window"),
                }
                continue;
            }
            let is_wheel = matches!(event.kind, PointerKind::Wheel { .. });
            let is_waiting = is_wheel && self.wheeled;
            if handled == Handled::No
                && let Some(command) = self.router.unhandled(event, self.contexts())
                && !(is_waiting && moves_on(&command))
            {
                // Each notch counts for the zoom.
                let notches = match event.kind {
                    PointerKind::Wheel { y, .. } if !moves_on(&command) => y.unsigned_abs(),
                    _ => 1,
                };
                let command = if is_wheel { turned(command) } else { command };
                commands.extend(std::iter::repeat_n(command, notches.clamp(1, 8) as usize));
            }
            let focus = self.state.focus;
            self.state.viewer.anchor = Some(event.position);
            self.run(engine, commands, now);
            self.state.viewer.anchor = None;
            // The frame that shows the item allows the next one.
            self.wheeled |= is_wheel && focus != self.state.focus;
        }
        self.run(engine, routed.commands, now);
    }

    /// A film that fits moves the window, UI spec section 9. A picture has the hold for this button.
    fn moves_window(&self, kind: PointerKind) -> bool {
        let view = self.state.viewer.view.as_ref();
        kind == PointerKind::DragStart(MouseButton::Left)
            && !self.state.full_screen
            && view.is_some_and(|view| view.kind() == MediaKind::Video)
    }

    /// Runs commands and those that they start. Returns the outcome of the first.
    pub fn run(&mut self, engine: &Engine, mut queue: Vec<Command>, now: Instant) -> Outcome {
        let mut first = None;
        let mut next = 0;
        while let Some(command) = queue.get(next).cloned() {
            next += 1;
            if next > MAX_COMMANDS {
                tracing::error!(?command, "too many commands in a row");
                break;
            }
            let (viewport, scale) = (self.viewport(), self.scale());
            let mut outcome = commands::run(
                &command,
                &mut CommandCx {
                    engine,
                    window: &mut self.state,
                    arg: command.arg.as_deref(),
                    viewport,
                    scale,
                    now,
                    commands: &mut queue,
                    requests: &mut self.requests,
                },
            );
            if outcome == Outcome::Ignored
                && self.state.mode != Mode::Browser
                && let Some(view) = &mut self.state.viewer.view
            {
                let mut cx = ViewCx {
                    engine,
                    viewport,
                    scale,
                    now,
                    dirty: &mut self.state.dirty,
                    commands: &mut queue,
                };
                if view.command(&command, &mut cx) == Handled::Yes {
                    outcome = Outcome::Done;
                }
            }
            if let Outcome::Refused(reason) = outcome {
                self.state.viewer.say(Notice::new(reason.text()));
                self.state.dirty |= Dirty::CHROME;
            }
            first.get_or_insert(outcome);
        }
        first.unwrap_or(Outcome::Ignored)
    }

    /// Gives the event to egui, and asks for a pass only when the interface can change by it. A
    /// pointer that moves over the picture costs no layout.
    fn feed(&mut self, event: &WindowEvent) {
        let covered = self.is_covered();
        let browser = self.shows_browser() || covered;
        let Some(ui) = &mut self.ui else { return };
        let before = ui.input.egui_input().events.len();
        // In a field they belong to its text, and elsewhere to the commands.
        let is_typing = ui.host.ctx().text_edit_focused();
        ui.input.set_clipboard_shortcuts(is_typing);
        let repaint = ui.input.on_window_event(&self.window, event).repaint;
        let was_over = ui.over;
        let wanted = match event {
            WindowEvent::CursorMoved { position, .. } => {
                ui.over = ui.is_at(*position, browser);
                ui.over || was_over || ui.host.is_active()
            }
            WindowEvent::CursorLeft { .. } => {
                ui.over = false;
                was_over || ui.host.is_active()
            }
            WindowEvent::MouseInput { .. }
            | WindowEvent::MouseWheel { .. }
            | WindowEvent::PinchGesture { .. } => browser || ui.over || ui.host.is_active(),
            _ => repaint,
        };
        if wanted {
            if matches!(event, WindowEvent::MouseInput { .. }) {
                ui.clicked = Some(Instant::now());
            }
            self.state.dirty |= Dirty::CHROME;
            if browser && !covered {
                self.state.dirty |= Dirty::BROWSER;
            }
        } else {
            // Nobody reads them until the next pass, which can be a film away.
            ui.input.egui_input_mut().events.truncate(before);
        }
    }

    /// The window is used or visible again, so the swapchain is worth another try.
    pub fn retry_now(&mut self) {
        self.busy = 0;
        self.timers.clear(Timer::Retry);
    }

    pub fn wants_frame(&self) -> bool {
        let size = self.window.inner_size();
        self.shown
            && !self.waits
            // The loop would spin until the device is there.
            && self.screen.is_some()
            && !self.state.dirty.is_empty()
            && !self.timers.is_set(Timer::Retry)
            && (!self.occluded || !self.finished)
            && size.width > 0
            && size.height > 0
    }

    pub fn set_opened(&mut self, set: SetId, focus: Option<ItemId>) -> Option<SetId> {
        self.opening = None;
        self.state.viewer.opened();
        self.state.flights.finish();
        if self.state.mode == Mode::Browser {
            self.state.browser.opened(set);
        } else {
            self.state.browser.failed();
        }
        self.state.focus = focus;
        self.state.dirty = Dirty::all();
        self.state.set.replace(set).filter(|old| *old != set)
    }

    pub fn set_full_screen(&mut self, on: bool) {
        self.window
            .set_fullscreen(on.then_some(Fullscreen::Borderless(None)));
        self.state.full_screen = on;
        self.state.viewer.name_shown(Instant::now());
        self.state.dirty |= Dirty::DISPLAY;
    }

    pub fn set_on_top(&self, on: bool) {
        self.window.set_window_level(if on {
            WindowLevel::AlwaysOnTop
        } else {
            WindowLevel::Normal
        });
    }

    /// Does nothing before the interface is there.
    pub fn copy_text(&mut self, text: String) {
        if let Some(ui) = &mut self.ui {
            ui.input.set_clipboard_text(text);
        }
    }

    /// A button of the strip that the system handles.
    pub fn click_strip(&mut self, button: StripButton) {
        match button {
            StripButton::Minimize => self.window.set_minimized(true),
            StripButton::Maximize => self.window.set_maximized(!self.window.is_maximized()),
            StripButton::Close => self.requests.push(Request::CloseWindow),
        }
    }

    /// Asks the monitor for its refresh rate when the window may have changed it.
    pub fn check_monitor(&mut self) {
        if std::mem::take(&mut self.monitor_changed) {
            let rate = self.window.current_monitor();
            let rate = rate.and_then(|monitor| monitor.refresh_rate_millihertz());
            self.refresh = rate.filter(|rate| *rate > 0).map_or(REFRESH, |rate| {
                Duration::from_secs_f64(1000.0 / f64::from(rate))
            });
            self.clock.set_interval(self.refresh);
        }
    }
}

impl Interface {
    fn new(window: &Window, ctx: egui::Context, theme: &Theme) -> Self {
        theme.apply(&ctx);
        let mut input = egui_winit::State::new(
            ctx.clone(),
            egui::ViewportId::ROOT,
            window,
            Some(window.scale_factor() as f32),
            window.theme(),
            None,
        );
        // Copy and paste are commands.
        input.set_clipboard_shortcuts(false);
        // The event for it came before this value existed.
        input.egui_input_mut().focused = window.has_focus();
        Self {
            host: EguiHost::new(ctx),
            input,
            over: false,
            clicked: None,
        }
    }

    /// Whether the interface is at this place.
    fn is_at(&self, position: PhysicalPosition<f64>, browser: bool) -> bool {
        let scale = f64::from(self.host.ctx().pixels_per_point());
        let position = position.to_logical::<f32>(scale);
        let position = egui::pos2(position.x, position.y);
        browser || self.host.covers(position, browser)
    }

    /// The input since the last pass. egui knows no time but that of the pass, which can wait for
    /// the display, so a pass with a click gets the time at which the click came.
    pub fn take_input(&mut self, window: &Window) -> egui::RawInput {
        let mut input = self.input.take_egui_input(window);
        if let (Some(time), Some(clicked)) = (&mut input.time, self.clicked.take()) {
            let last = self.host.ctx().input(|input| input.time);
            *time = (*time - clicked.elapsed().as_secs_f64()).max(last);
        }
        input
    }

    /// A text field and a menu take every key. A button that has the focus takes those that press
    /// it and move on, so the arrows still go to the next picture.
    ///
    /// The settings page takes everything that moves on it or types. Other keys keep their
    /// commands, also while its search has the focus.
    fn wants(&self, event: &WindowEvent, on_page: bool, held: ModifiersState) -> bool {
        let WindowEvent::KeyboardInput { event, .. } = event else {
            return false;
        };
        let ctx = self.host.ctx();
        if on_page && !ctx.any_popup_open() {
            return settings::takes_key(&event.logical_key, held);
        }
        if ctx.text_edit_focused() || ctx.any_popup_open() {
            return true;
        }
        let arrows = [NamedKey::ArrowUp, NamedKey::ArrowDown].map(Key::Named);
        if arrows.contains(&event.logical_key) && sidebar::has_focus(ctx) {
            return event.state == ElementState::Pressed;
        }
        let key = [NamedKey::Tab, NamedKey::Enter, NamedKey::Space].map(Key::Named);
        event.state == ElementState::Pressed
            && ctx.egui_wants_keyboard_input()
            && key.contains(&event.logical_key)
    }
}

/// Whether the command, or one of those that a key or the wheel may stand for, shows another item.
fn moves_on(command: &Command) -> bool {
    let list = command.arg.as_deref().unwrap_or_default();
    command.id.0.starts_with("nav.") || list.lines().any(|line| line.starts_with("nav."))
}

fn theme(window: &Window, settings: &Settings) -> Theme {
    let contrast = match settings.text("appearance.contrast").as_str() {
        "on" => true,
        "off" => false,
        _ => fm_platform::high_contrast(),
    };
    let density = match settings.text("appearance.density").as_str() {
        "touch" => Density::Touch,
        _ => Density::Regular,
    };
    let kind = match (settings.appearance.theme, window.theme()) {
        _ if contrast => ThemeKind::HighContrast,
        (ThemeChoice::Light, _) | (ThemeChoice::System, Some(winit::window::Theme::Light)) => {
            ThemeKind::Light
        }
        _ => ThemeKind::Dark,
    };
    let accent = settings.text("appearance.accent");
    Theme::new(kind).with_accent(&accent).with_density(density)
}

/// What a notch of the wheel does when the settings turn it round.
fn turned(command: Command) -> Command {
    let name = match command.id.0 {
        "nav.next" if tune::REVERSE_WHEEL.is_on() => "nav.previous",
        "nav.previous" if tune::REVERSE_WHEEL.is_on() => "nav.next",
        "view.zoom_in" if tune::REVERSE_ZOOM.is_on() => "view.zoom_out",
        "view.zoom_out" if tune::REVERSE_ZOOM.is_on() => "view.zoom_in",
        _ => return command,
    };
    Command::new(name)
}

/// The size of a new window on a monitor with `room` logical pixels.
/// Where the last window was, when a monitor still shows that place.
fn placed(
    attributes: WindowAttributes,
    last: &WindowGeometry,
    event_loop: &ActiveEventLoop,
) -> WindowAttributes {
    let position = last.position.map(|[x, y]| {
        PhysicalPosition::new(
            (x * last.scale).round() as i32,
            (y * last.scale).round() as i32,
        )
    });
    let monitor = position.and_then(|position| {
        event_loop.available_monitors().find(|monitor| {
            let (at, size) = (monitor.position(), monitor.size());
            // Enough of the title bar to take hold of it.
            let (x, y) = (position.x + GRIP, position.y + GRIP);
            x >= at.x
                && y >= at.y
                && x < at.x + size.width as i32 - GRIP
                && y < at.y + size.height as i32 - GRIP
        })
    });
    let room = monitor
        .as_ref()
        .map(|monitor| monitor.size().to_logical(monitor.scale_factor()));
    let size = LogicalSize::from(last.size);
    let attributes = attributes.with_inner_size(room.map_or(size, |room| fitting(size, room)));
    match position.filter(|_| monitor.is_some()) {
        Some(position) => attributes.with_position(position),
        None => attributes,
    }
}

fn fitting(size: LogicalSize<f64>, room: LogicalSize<f64>) -> LogicalSize<f64> {
    let side = |wanted: f64, least: f64, room: f64, reserved: f64| {
        wanted.min(room - reserved).max(least).floor()
    };
    LogicalSize::new(
        side(size.width, MIN_SIZE.width, room.width, RESERVED.width),
        side(size.height, MIN_SIZE.height, room.height, RESERVED.height),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_window_fits_the_monitor() {
        let size = |width, height| {
            let LogicalSize { width, height } = fitting(SIZE, LogicalSize::new(width, height));
            [width, height]
        };
        assert_eq!(size(2560.0, 1440.0), [1200.0, 800.0]);
        // The virtual screen of the smoke job.
        assert_eq!(size(1280.0, 900.0), [1200.0, 800.0]);
        // 1920 x 1080 at 125% and at 150%.
        assert_eq!(size(1536.0, 864.0), [1200.0, 768.0]);
        assert_eq!(size(1280.0, 720.0), [1200.0, 624.0]);
        assert_eq!(size(300.0, 200.0), [480.0, 320.0]);
    }
}
