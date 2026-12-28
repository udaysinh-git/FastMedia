//! The way of the frames from mpv to the compositor, 02 section 6.
//!
//! A thread draws whenever mpv has a frame and publishes the texture. The interface takes the
//! newest one and never waits. How a frame gets into a texture is up to a [`FramePort`]: through
//! main memory, or through textures that both sides share.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use std::{fmt, io};

use fm_gpu::GpuContext;
use fm_mpv_sys::RenderContext;
use fm_scene::SurfaceFrame;

use crate::player::Wake;
use crate::software::Colors;

/// Draws the current frame of mpv into a texture of the device.
pub trait FramePort {
    /// `size` is the one on screen in physical pixels, without the turn of the video.
    fn draw(
        &mut self,
        mpv: &mut RenderContext,
        gpu: &GpuContext,
        size: [u32; 2],
    ) -> Result<Drawn, PortError>;
}

/// A frame, and how long its thread was busy with it.
pub struct Drawn {
    /// Its number is not set yet.
    pub frame: SurfaceFrame,
    /// Until mpv had drawn it, or had told the GPU how to.
    pub picture: Duration,
    /// Until the device of the window has it: the upload, or the wait for the GPU.
    pub hand_over: Duration,
}

/// The way that the frames of a film take.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum FramePath {
    /// mpv converts and scales on the processor, and each frame is uploaded.
    #[default]
    Memory,
    /// mpv draws on the GPU, into textures that the window reads.
    Gpu,
}

/// Which way to take, for [`crate::Player::set_frames`].
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Frames {
    /// The GPU where there is a real one and the settings allow it.
    #[default]
    Automatic,
    Memory,
    /// As the settings say, but also with a GPU that is only software. For tests.
    AnyGpu,
    /// The GPU for all films, even one that is only software. For tests and measurements.
    Gpu,
}

/// What the frames of the open file have cost.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FrameReport {
    pub path: FramePath,
    pub drawn: u64,
    /// Of all frames together, see [`Drawn`].
    pub picture: Duration,
    pub hand_over: Duration,
    /// The slowest frame.
    pub longest: Duration,
}

/// Why no more frames come on this way.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Broken {
    /// The window has another device now.
    OtherDevice,
    Failed,
}

#[derive(Debug, thiserror::Error)]
pub enum PortError {
    #[error("mpv: {0}")]
    Mpv(#[from] fm_mpv_sys::Error),
    #[error("GPU: {0}")]
    Gpu(String),
    /// The window still needs all frames that it has. The next one may find a place.
    #[error("no texture is free")]
    Busy,
    #[error("the window has another device")]
    OtherDevice,
}

/// What the threads tell the one that draws, and what it gives back.
#[derive(Default)]
pub(crate) struct Exchange {
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    /// mpv has called.
    updated: bool,
    target: Option<Target>,
    /// Frames of the last file do not count.
    open: bool,
    latest: Option<SurfaceFrame>,
    /// Counts the frames of all ways.
    revision: u64,
    colors: Colors,
    /// The last frame was drawn with other ones.
    recolored: bool,
    quit: bool,
    /// The device of the window, which is known before the size of the film.
    gpu: Option<GpuContext>,
    frames: Frames,
    broken: Option<Broken>,
    report: FrameReport,
    /// The next frame on the GPU fails. For tests.
    breaks: bool,
}

#[derive(Clone)]
struct Target {
    gpu: GpuContext,
    size: [u32; 2],
}

impl fmt::Debug for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?} on device {}", self.size, self.gpu.generation)
    }
}

impl Target {
    fn is(&self, gpu: &GpuContext, size: [u32; 2]) -> bool {
        self.size == size && self.gpu.generation == gpu.generation
    }
}

impl Exchange {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn updated(&self) {
        self.lock().updated = true;
        self.changed.notify_all();
    }

    pub fn set_gpu(&self, gpu: &GpuContext) {
        let mut state = self.lock();
        let is_known = |old: &GpuContext| old.generation == gpu.generation;
        if !state.gpu.as_ref().is_some_and(is_known) {
            state.gpu = Some(gpu.clone());
            drop(state);
            self.changed.notify_all();
        }
    }

    /// Waits for the device of the window, but only while `goes_on` says so.
    pub fn gpu_within(&self, limit: Duration, goes_on: impl Fn() -> bool) -> Option<GpuContext> {
        const LOOK_AGAIN: Duration = Duration::from_millis(20);
        let start = Instant::now();
        let mut state = self.lock();
        while state.gpu.is_none() && !state.quit && start.elapsed() < limit && goes_on() {
            let waited = self.changed.wait_timeout(state, LOOK_AGAIN);
            state = waited.unwrap_or_else(PoisonError::into_inner).0;
        }
        state.gpu.clone()
    }

    pub fn set_frames(&self, frames: Frames) {
        self.lock().frames = frames;
    }

    pub fn frames(&self) -> Frames {
        self.lock().frames
    }

    pub fn break_next(&self) {
        self.lock().breaks = true;
        self.changed.notify_all();
    }

    pub fn set_broken(&self, broken: Broken) {
        self.lock().broken = Some(broken);
    }

    pub fn take_broken(&self) -> Option<Broken> {
        self.lock().broken.take()
    }

    pub fn report(&self) -> FrameReport {
        self.lock().report
    }

    /// Ready for another thread that draws. The last frame stays until it has one.
    pub fn renew(&self, path: FramePath) {
        let mut state = self.lock();
        (state.quit, state.updated, state.broken) = (false, false, None);
        state.report = FrameReport {
            path,
            ..FrameReport::default()
        };
    }

    pub fn set_target(&self, gpu: &GpuContext, size: [u32; 2]) {
        self.set_gpu(gpu);
        let mut state = self.lock();
        if state.target.as_ref().is_some_and(|old| old.is(gpu, size)) {
            return;
        }
        state.target = (!size.contains(&0)).then(|| Target {
            gpu: gpu.clone(),
            size,
        });
        drop(state);
        self.changed.notify_all();
    }

    /// Lets frames through, or drops the last one and those that follow.
    pub fn set_open(&self, open: bool) {
        let mut state = self.lock();
        state.open = open;
        if open {
            state.report = FrameReport {
                path: state.report.path,
                ..FrameReport::default()
            };
        } else {
            state.latest = None;
        }
        drop(state);
        self.changed.notify_all();
    }

    pub fn colors(&self) -> Colors {
        self.lock().colors
    }

    /// Of the film that mpv shows now. The frame on screen is drawn again when they are other ones.
    pub fn set_colors(&self, colors: Colors) {
        let mut state = self.lock();
        if state.colors == colors {
            return;
        }
        state.colors = colors;
        state.recolored = true;
        drop(state);
        self.changed.notify_all();
    }

    pub fn latest(&self) -> Option<SurfaceFrame> {
        self.lock().latest.clone()
    }

    pub fn quit(&self) {
        self.lock().quit = true;
        self.changed.notify_all();
    }
}

/// Starts the thread that owns the render context. It ends after [`Exchange::quit`]. `broken` is
/// called when a port on the GPU cannot go on, and then the thread only waits for its end.
pub(crate) fn start(
    mpv: RenderContext,
    port: Box<dyn FramePort + Send>,
    exchange: Arc<Exchange>,
    wake: Wake,
    broken: impl Fn() + Send + 'static,
) -> io::Result<JoinHandle<()>> {
    thread::Builder::new()
        .name("video frames".into())
        .spawn(move || run(mpv, port, &exchange, &wake, &broken))
}

fn run(
    mut mpv: RenderContext,
    mut port: Box<dyn FramePort + Send>,
    exchange: &Exchange,
    wake: &Wake,
    broken: &dyn Fn(),
) {
    let is_gpu = exchange.report().path == FramePath::Gpu;
    // The size and device of the last frame that was drawn.
    let mut drawn: Option<Target> = None;
    // mpv has a frame that no texture shows.
    let mut waiting = false;
    let mut failed = false;
    loop {
        let (updated, recolored, target) = {
            let mut state = exchange.lock();
            loop {
                if state.quit {
                    return;
                }
                let target = state.target.clone();
                let target = target.filter(|target| state.open && !target.gpu.is_lost());
                let is_new = target.as_ref().is_some_and(|new| {
                    !drawn.as_ref().is_some_and(|old| old.is(&new.gpu, new.size))
                });
                let is_due = target.is_some() && waiting;
                let is_other = is_new || state.recolored;
                if state.updated || is_due || is_other && drawn.is_some() {
                    let updated = std::mem::take(&mut state.updated);
                    break (updated, std::mem::take(&mut state.recolored), target);
                }
                let waited = exchange.changed.wait(state);
                state = waited.unwrap_or_else(PoisonError::into_inner);
            }
        };
        let fresh = updated && mpv.update();
        waiting |= fresh;
        let Some(target) = target else {
            if fresh && let Err(error) = mpv.skip() {
                tracing::debug!(%error, "mpv keeps a frame");
            }
            drawn = None;
            continue;
        };
        let is_other = drawn
            .as_ref()
            .is_some_and(|old| recolored || !old.is(&target.gpu, target.size));
        if !waiting && !is_other {
            continue;
        }
        waiting = false;
        let result = if is_gpu && std::mem::take(&mut exchange.lock().breaks) {
            Err(PortError::Gpu("a test asked for an error".into()))
        } else {
            port.draw(&mut mpv, &target.gpu, target.size)
        };
        drawn = Some(target);
        match result {
            Ok(Drawn {
                mut frame,
                picture,
                hand_over,
            }) => {
                failed = false;
                let mut state = exchange.lock();
                if state.open {
                    state.revision += 1;
                    frame.revision = state.revision;
                    state.latest = Some(frame);
                    let report = &mut state.report;
                    report.drawn += 1;
                    report.picture += picture;
                    report.hand_over += hand_over;
                    report.longest = report.longest.max(picture + hand_over);
                    drop(state);
                    wake();
                }
            }
            Err(PortError::Busy) => {
                if let Err(error) = mpv.skip() {
                    tracing::debug!(%error, "mpv keeps a frame");
                }
            }
            Err(error) if is_gpu => {
                let is_other = matches!(error, PortError::OtherDevice);
                if !is_other {
                    tracing::warn!(%error, "films leave the GPU");
                }
                exchange.set_broken(if is_other {
                    Broken::OtherDevice
                } else {
                    Broken::Failed
                });
                broken();
                let mut state = exchange.lock();
                while !state.quit {
                    let waited = exchange.changed.wait(state);
                    state = waited.unwrap_or_else(PoisonError::into_inner);
                }
                return;
            }
            Err(error) => {
                // Once, since the next frame most likely fails as well.
                if !std::mem::replace(&mut failed, true) {
                    tracing::warn!(%error, "a video frame cannot be drawn");
                }
            }
        }
    }
}
