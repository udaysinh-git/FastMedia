use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use std::{fs, io};

use fm_core::{Mark, Timeline};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{
    ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy, OwnedDisplayHandle,
};
use winit::window::{Theme, Window, WindowId};

use crate::present::{Frame, PresentError, Presented, Presenter};
use crate::redraw::{Dirty, Timer, Timers};

/// The window appears after this time even if no picture is ready.
const SHOW_AFTER: Duration = Duration::from_millis(100);
const RETRY_AFTER: Duration = Duration::from_millis(100);
const RETRY_OCCLUDED_AFTER: Duration = Duration::from_secs(1);

pub(crate) const SIZE: LogicalSize<f64> = LogicalSize::new(1200.0, 800.0);
const MIN_SIZE: LogicalSize<f64> = LogicalSize::new(480.0, 320.0);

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
    Present(PresentError),
    #[error("cannot write the timing file: {0}")]
    Timing(io::Error),
}

#[derive(Default)]
pub struct Options {
    /// A preview does not count.
    pub exit_after_first_frame: bool,
    /// Receives the marks of `Timeline::global` at the same moment.
    pub timing_json: Option<PathBuf>,
    /// Commands to replay, see `script`. Does nothing without the `automation` feature.
    pub script: Option<PathBuf>,
}

#[derive(Debug)]
enum UserEvent {
    Wake,
}

/// Wakes the event loop from any thread. Never blocks. Calls before the loop runs are kept, and
/// several calls between two turns of the loop count as one.
#[derive(Clone)]
pub struct Waker {
    proxy: EventLoopProxy<UserEvent>,
    pending: Arc<AtomicBool>,
}

impl Waker {
    pub fn wake(&self) {
        if !self.pending.swap(true, Ordering::AcqRel) {
            // The loop has ended if this fails, and then nobody is left to wake.
            let _ = self.proxy.send_event(UserEvent::Wake);
        }
    }
}

/// Counts presented frames. At rest the number stays the same.
#[derive(Clone, Default)]
pub struct FrameCounter(Arc<AtomicU64>);

impl FrameCounter {
    pub fn get(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
}

/// The event loop before it runs. Create it on the main thread, once per process.
pub struct Shell {
    event_loop: EventLoop<UserEvent>,
    waker: Waker,
    frames: FrameCounter,
}

impl Shell {
    pub fn new() -> Result<Self, ShellError> {
        if let Some(library) = fm_platform::missing_library() {
            return Err(ShellError::MissingLibrary(library));
        }
        let event_loop = EventLoop::with_user_event().build()?;
        let waker = Waker {
            proxy: event_loop.create_proxy(),
            pending: Arc::default(),
        };
        Ok(Self {
            event_loop,
            waker,
            frames: FrameCounter::default(),
        })
    }

    pub fn waker(&self) -> Waker {
        self.waker.clone()
    }

    pub fn frames(&self) -> FrameCounter {
        self.frames.clone()
    }

    /// OpenGL on Wayland needs it to make a surface.
    pub(crate) fn display(&self) -> OwnedDisplayHandle {
        self.event_loop.owned_display_handle()
    }

    /// Returns when the window is closed, or after the first frame if the options say so.
    pub fn run(self, options: Options, presenter: impl Presenter) -> Result<(), ShellError> {
        let mut app = App {
            options,
            presenter,
            wake_pending: self.waker.pending,
            frames: self.frames,
            window: None,
            shown: false,
            occluded: false,
            pictured: false,
            finished: false,
            dirty: Dirty::empty(),
            timers: Timers::default(),
            result: Ok(()),
        };
        self.event_loop.run_app(&mut app)?;
        app.result
    }
}

struct App<P> {
    options: Options,
    presenter: P,
    wake_pending: Arc<AtomicBool>,
    frames: FrameCounter,
    window: Option<Arc<Window>>,
    shown: bool,
    occluded: bool,
    /// A frame with a picture or its preview has been presented.
    pictured: bool,
    /// The final frame has been presented.
    finished: bool,
    dirty: Dirty,
    timers: Timers,
    result: Result<(), ShellError>,
}

impl<P: Presenter> App<P> {
    fn open(&mut self, event_loop: &ActiveEventLoop) -> Result<(), ShellError> {
        let attributes = Window::default_attributes()
            .with_title("FastMedia")
            .with_inner_size(SIZE)
            .with_min_inner_size(MIN_SIZE)
            .with_visible(false);
        // The desktop finds the icon by the name of the desktop file.
        #[cfg(target_os = "linux")]
        let attributes = winit::platform::wayland::WindowAttributesExtWayland::with_name(
            attributes,
            "io.github.udaysinh_git.FastMedia",
            "fastmedia",
        );
        self.timers.set(Timer::Show, Instant::now() + SHOW_AFTER);
        let window = Arc::new(event_loop.create_window(attributes)?);
        self.presenter
            .attach(window.clone())
            .map_err(ShellError::Present)?;
        self.window = Some(window);
        self.poll()
    }

    fn poll(&mut self) -> Result<(), ShellError> {
        self.dirty |= self.presenter.poll().map_err(ShellError::Present)?;
        Ok(())
    }

    /// Shows the window and decides whether the next frame is due and how long to sleep.
    fn turn(&mut self, event_loop: &ActiveEventLoop) -> Result<(), ShellError> {
        let now = Instant::now();
        let Some(window) = self.window.clone() else {
            return Ok(());
        };
        if self.timers.take_due(Timer::Retry, now) {
            self.dirty |= Dirty::GEOMETRY;
        }
        if !self.shown
            && (self.timers.take_due(Timer::Show, now) || self.dirty.contains(Dirty::MEDIA))
        {
            // Hidden windows get no `RedrawRequested` on Windows, so the first frame is drawn here.
            let drawn = self.draw(&window)?;
            if !drawn {
                // Enough on macOS. Windows keeps nothing that is painted while hidden.
                fm_platform::paint_canvas(&window, canvas(&window));
            }
            window.set_visible(true);
            self.shown = true;
            self.timers.clear(Timer::Show);
            if !drawn {
                // Some systems have no swapchain image for a hidden window. Now they have.
                if self.timers.is_set(Timer::Retry) {
                    self.timers.clear(Timer::Retry);
                    self.dirty |= Dirty::GEOMETRY;
                }
                fm_platform::paint_canvas(&window, canvas(&window));
            }
            self.after_picture(event_loop)?;
        }
        if self.wants_frame(&window) {
            window.request_redraw();
        }
        event_loop.set_control_flow(match self.timers.next() {
            Some(at) => ControlFlow::WaitUntil(at),
            None => ControlFlow::Wait,
        });
        Ok(())
    }

    fn wants_frame(&self, window: &Window) -> bool {
        let size = window.inner_size();
        self.shown
            && !self.dirty.is_empty()
            && !self.timers.is_set(Timer::Retry)
            && (!self.occluded || !self.finished)
            && size.width > 0
            && size.height > 0
    }

    /// Returns whether a frame was presented.
    fn draw(&mut self, window: &Window) -> Result<bool, ShellError> {
        let size = window.inner_size();
        if size.width == 0 || size.height == 0 {
            return Ok(false);
        }
        let frame = Frame {
            size,
            scale: window.scale_factor(),
            canvas: canvas(window),
        };
        let presented = self
            .presenter
            .present(&frame)
            .map_err(ShellError::Present)?;
        self.dirty = Dirty::empty();
        match presented {
            Presented::Busy => self.timers.set(Timer::Retry, Instant::now() + RETRY_AFTER),
            Presented::Occluded => {
                self.timers
                    .set(Timer::Retry, Instant::now() + RETRY_OCCLUDED_AFTER);
            }
            Presented::NotReady => {}
            Presented::Canvas | Presented::Preview | Presented::Picture => {
                self.frames.0.fetch_add(1, Ordering::Relaxed);
                self.pictured |= presented != Presented::Canvas;
                self.finished |= presented == Presented::Picture;
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn after_picture(&mut self, event_loop: &ActiveEventLoop) -> Result<(), ShellError> {
        if !self.pictured {
            return Ok(());
        }
        Timeline::global().mark(Mark::FirstPresent);
        if !self.finished {
            return Ok(());
        }
        if let Some(path) = self.options.timing_json.take() {
            fs::write(path, Timeline::global().to_json()).map_err(ShellError::Timing)?;
        }
        if self.options.exit_after_first_frame {
            event_loop.exit();
        }
        Ok(())
    }

    fn check(&mut self, event_loop: &ActiveEventLoop, result: Result<(), ShellError>) {
        if let Err(error) = result {
            tracing::error!(%error, "the event loop ends");
            // The first error is the cause.
            if self.result.is_ok() {
                self.result = Err(error);
            }
            event_loop.exit();
        }
    }
}

impl<P: Presenter> ApplicationHandler<UserEvent> for App<P> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_none() {
            let result = self.open(event_loop);
            self.check(event_loop, result);
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::Wake => {
                // Before the poll, so that work finished during it wakes the loop again.
                self.wake_pending.store(false, Ordering::Release);
                if self.window.is_some() {
                    let result = self.poll();
                    self.check(event_loop, result);
                }
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                self.dirty |= Dirty::GEOMETRY;
            }
            WindowEvent::ThemeChanged(_) => self.dirty |= Dirty::DISPLAY,
            WindowEvent::Occluded(occluded) => {
                self.occluded = occluded;
                if !occluded {
                    self.timers.clear(Timer::Retry);
                    self.dirty |= Dirty::DISPLAY;
                }
            }
            WindowEvent::RedrawRequested if self.shown && !event_loop.exiting() => {
                let Some(window) = self.window.clone() else {
                    return;
                };
                let result = self.draw(&window).and_then(|drawn| {
                    if !drawn && !self.pictured {
                        fm_platform::paint_canvas(&window, canvas(&window));
                    }
                    self.after_picture(event_loop)
                });
                self.check(event_loop, result);
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if !event_loop.exiting() {
            let result = self.turn(event_loop);
            self.check(event_loop, result);
        }
    }
}

/// The token `canvas` of the UI spec, section 11.
fn canvas(window: &Window) -> [u8; 3] {
    match window.theme() {
        Some(Theme::Light) => [0xE6; 3],
        _ => [0x18; 3],
    }
}
