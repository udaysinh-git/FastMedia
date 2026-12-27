//! One window: its state, input, interface and the timers that wake it.

use std::sync::Arc;
use std::time::{Duration, Instant};

use fm_core::{Demand, ItemId, SetId, ViewId};
use fm_engine::{Engine, OpId};
use fm_gpu::Rect;
use fm_motion::MotionClock;
use fm_platform::{StripButton, WindowFrame};
use fm_scene::Compositor;
use fm_ui::Theme;
use fm_ui::theme::ThemeKind;
use winit::dpi::LogicalSize;
use winit::event::WindowEvent;
use winit::event_loop::ActiveEventLoop;
use winit::window::{Fullscreen, Window, WindowLevel};

use crate::commands::{self, Command, CommandCx, Contexts, Outcome, Request};
use crate::event_loop::{Shared, ShellError};
use crate::host::EguiHost;
use crate::input::{RouteCx, Routed, Router};
use crate::media::{Handled, ViewCx};
use crate::present::{FrameLog, Screen};
use crate::redraw::{Dirty, Timer, Timers};
use crate::screen::ScreenOut;
use crate::startup::Layers;
use crate::state::{Mode, WindowState};

/// The first window in logical pixels, when the monitor has room for it.
pub(crate) const SIZE: LogicalSize<f64> = LogicalSize::new(1200.0, 800.0);
const MIN_SIZE: LogicalSize<f64> = LogicalSize::new(480.0, 320.0);
/// Title bar, borders and task bar. winit does not know the work area of a monitor.
const RESERVED: LogicalSize<f64> = LogicalSize::new(16.0, 96.0);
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
    /// The pipelines of `compositor` are being built.
    pub layers_asked: bool,
    pub screen: Option<Screen>,
    /// Of the last pass of egui.
    pub out: ScreenOut,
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
    /// Text over the canvas.
    pub notice: Option<String>,
    /// The open command whose answer belongs to this window.
    pub opening: Option<OpId>,
    /// Work for the event loop.
    pub requests: Vec<Request>,
    pub theme: Theme,
    /// Rises with every focus, over all windows.
    pub last_used: u64,
    pub shown: bool,
    pub occluded: bool,
    /// Shows the picture of `Startup`.
    pub first: bool,
    /// A frame has been presented.
    pub drawn: bool,
    /// A frame with the final picture has been presented.
    pub finished: bool,
    pub window: Arc<Window>,
}

/// egui with the input of one window.
pub(crate) struct Interface {
    pub host: EguiHost,
    pub input: egui_winit::State,
    /// The pointer is over the interface.
    over: bool,
}

impl AppWindow {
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
            .with_inner_size(room.map_or(SIZE, fitting))
            .with_min_inner_size(MIN_SIZE)
            .with_visible(false);
        // The desktop finds the icon by the name of the desktop file.
        #[cfg(target_os = "linux")]
        let attributes = winit::platform::wayland::WindowAttributesExtWayland::with_name(
            attributes,
            "io.github.udaysinh_git.FastMedia",
            "fastmedia",
        );
        let attributes = fm_platform::window_attributes(attributes, activation);
        let window = Arc::new(event_loop.create_window(attributes)?);
        let frame = match fm_platform::attach_frame(&window, &shared.sink) {
            Ok(frame) => Some(frame),
            Err(error) => {
                tracing::warn!(%error, "the window keeps the frame of the system");
                None
            }
        };
        let mut opened = Self {
            state: WindowState::new(view, mode),
            router: Router::default(),
            frame,
            ui: None,
            compositor: None,
            layers_asked: false,
            screen: None,
            out: ScreenOut::default(),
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
            notice: None,
            opening: None,
            requests: Vec::new(),
            theme: theme(&window),
            last_used: 0,
            shown: false,
            occluded: false,
            first: false,
            drawn: false,
            finished: false,
            window,
        };
        opened.set_frame_theme();
        Ok(opened)
    }

    pub fn canvas(&self) -> [u8; 3] {
        if self.state.full_screen {
            self.theme.color.canvas_full
        } else {
            self.theme.color.canvas
        }
    }

    pub fn system_buttons(&self) -> bool {
        self.frame
            .as_ref()
            .is_none_or(|frame| !frame.draws_buttons())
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

    /// Area of the media in physical pixels.
    pub fn viewport(&self) -> Rect {
        let size = self.window.inner_size();
        let whole = Rect::new(0.0, 0.0, size.width as f32, size.height as f32);
        self.out.regions.canvas.unwrap_or(whole)
    }

    pub fn scale(&self) -> f32 {
        self.window.scale_factor() as f32
    }

    fn contexts(&self) -> Contexts {
        let mode = match self.state.mode {
            Mode::Browser => Contexts::BROWSER,
            Mode::Viewer { .. } | Mode::Look => Contexts::VIEWER,
        };
        let view = self.state.viewer.view.as_ref();
        mode | Contexts::EVERYWHERE | view.map_or(Contexts::empty(), |view| view.contexts())
    }

    /// The later pipelines are ready.
    pub fn attach_layers(&mut self, shared: &Shared, layers: Layers) {
        self.layers_asked = false;
        let Some(gpu) = &shared.gpu else { return };
        // They belong to a device that was lost in the meantime.
        if layers.generation != gpu.context.generation {
            return;
        }
        let ui = self
            .ui
            .get_or_insert_with(|| Interface::new(&self.window, layers.ctx, &self.theme));
        ui.input
            .set_max_texture_side(gpu.context.caps.max_texture_2d as usize);
        ui.host.attach(&gpu.context, layers.renderers);
        self.compositor = Some(layers.compositor);
        self.state.dirty |= Dirty::UI;
    }

    /// Drops everything that belongs to the device.
    pub fn device_lost(&mut self) {
        self.state.viewer.view = None;
        self.compositor = None;
        self.layers_asked = false;
        self.screen = None;
        if let Some(ui) = &mut self.ui {
            ui.host.detach();
        }
        self.state.dirty = Dirty::all();
    }

    /// Everything but redraw, resize and close, which belong to the loop.
    pub fn event(&mut self, engine: &Engine, event: &WindowEvent) {
        let now = Instant::now();
        match event {
            WindowEvent::ThemeChanged(_) => {
                self.theme = theme(&self.window);
                self.set_frame_theme();
                if let Some(ui) = &self.ui {
                    self.theme.apply(ui.host.ctx());
                }
                self.state.dirty |= Dirty::DISPLAY;
            }
            WindowEvent::Moved(_) => self.monitor_changed = true,
            WindowEvent::Focused(true) => self.monitor_changed = true,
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
        let routed = self.route(now, |router, cx| router.route(event, cx));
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

    /// The time the router has asked for has come.
    pub fn tick(&mut self, engine: &Engine) {
        let now = Instant::now();
        let routed = self.route(now, Router::tick);
        self.serve(engine, routed, now);
    }

    fn route(
        &mut self,
        now: Instant,
        ask: impl FnOnce(&mut Router, &RouteCx<'_>) -> Routed,
    ) -> Routed {
        let cx = RouteCx {
            contexts: self.contexts(),
            regions: &self.out.regions,
            egui_wants_keys: self.ui.as_ref().is_some_and(Interface::wants_keys),
            egui_wants_pointer: self
                .ui
                .as_ref()
                .is_some_and(|ui| ui.over || ui.host.is_active()),
            scale: self.window.scale_factor() as f32,
            now,
        };
        let routed = ask(&mut self.router, &cx);
        self.timers.put(Timer::Input, self.router.deadline());
        routed
    }

    fn serve(&mut self, engine: &Engine, routed: Routed, now: Instant) {
        let mut commands = Vec::new();
        for event in &routed.pointer {
            let (viewport, scale) = (self.viewport(), self.scale());
            let handled = match &mut self.state.viewer.view {
                Some(view) => view.pointer(
                    event,
                    &mut ViewCx {
                        engine,
                        viewport,
                        scale,
                        now,
                        dirty: &mut self.state.dirty,
                        commands: &mut commands,
                    },
                ),
                None => Handled::No,
            };
            if handled == Handled::No {
                commands.extend(self.router.unhandled(event, self.contexts()));
            }
        }
        commands.extend(routed.commands);
        self.run(engine, commands, now);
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
                tracing::info!(?command, ?reason, "refused");
            }
            first.get_or_insert(outcome);
        }
        first.unwrap_or(Outcome::Ignored)
    }

    /// Gives the event to egui, and asks for a pass only when the interface can change by it. A
    /// pointer that moves over the picture costs no layout.
    fn feed(&mut self, event: &WindowEvent) {
        let browser = self.shows_browser();
        let Some(ui) = &mut self.ui else { return };
        let before = ui.input.egui_input().events.len();
        let repaint = ui.input.on_window_event(&self.window, event).repaint;
        let was_over = ui.over;
        let wanted = match event {
            WindowEvent::CursorMoved { position, .. } => {
                let scale = f64::from(ui.host.ctx().pixels_per_point());
                let position = position.to_logical::<f32>(scale);
                let position = egui::pos2(position.x, position.y);
                ui.over = ui.host.covers(position, browser);
                ui.over || was_over || ui.host.is_active()
            }
            WindowEvent::CursorLeft { .. } => {
                ui.over = false;
                was_over || ui.host.is_active()
            }
            WindowEvent::MouseInput { .. }
            | WindowEvent::MouseWheel { .. }
            | WindowEvent::PinchGesture { .. } => ui.over || ui.host.is_active(),
            _ => repaint,
        };
        if wanted {
            self.state.dirty |= Dirty::CHROME;
            if browser {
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
        self.state.focus = focus;
        self.state.dirty = Dirty::all();
        self.state.set.replace(set).filter(|old| *old != set)
    }

    pub fn set_full_screen(&mut self, on: bool) {
        self.window
            .set_fullscreen(on.then_some(Fullscreen::Borderless(None)));
        self.state.full_screen = on;
        self.state.dirty |= Dirty::DISPLAY;
    }

    pub fn set_on_top(&self, on: bool) {
        self.window.set_window_level(if on {
            WindowLevel::AlwaysOnTop
        } else {
            WindowLevel::Normal
        });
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
        }
    }

    fn wants_keys(&self) -> bool {
        let ctx = self.host.ctx();
        ctx.egui_wants_keyboard_input() || ctx.any_popup_open()
    }
}

fn theme(window: &Window) -> Theme {
    Theme::new(match window.theme() {
        Some(winit::window::Theme::Light) => ThemeKind::Light,
        _ => ThemeKind::Dark,
    })
}

/// The size of a new window on a monitor with `room` logical pixels.
fn fitting(room: LogicalSize<f64>) -> LogicalSize<f64> {
    let side = |wanted: f64, least: f64, room: f64, reserved: f64| {
        wanted.min(room - reserved).max(least).floor()
    };
    LogicalSize::new(
        side(SIZE.width, MIN_SIZE.width, room.width, RESERVED.width),
        side(SIZE.height, MIN_SIZE.height, room.height, RESERVED.height),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_window_fits_the_monitor() {
        let size = |width, height| {
            let LogicalSize { width, height } = fitting(LogicalSize::new(width, height));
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
