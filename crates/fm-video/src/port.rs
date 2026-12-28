//! The way of the frames from mpv to the compositor, 02 section 6.
//!
//! A thread draws whenever mpv has a frame and publishes the texture. The interface takes the
//! newest one and never waits. How a frame gets into a texture is up to a [`FramePort`]: today
//! through main memory, later through textures that both sides share.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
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
    ) -> Result<SurfaceFrame, PortError>;
}

#[derive(Debug, thiserror::Error)]
pub enum PortError {
    #[error("mpv: {0}")]
    Mpv(#[from] fm_mpv_sys::Error),
    #[error("GPU: {0}")]
    Gpu(String),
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
    colors: Colors,
    /// The last frame was drawn with other ones.
    recolored: bool,
    quit: bool,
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

    pub fn set_target(&self, gpu: &GpuContext, size: [u32; 2]) {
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
        if !open {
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

/// Starts the thread that owns the render context. It ends after [`Exchange::quit`].
pub(crate) fn start(
    mpv: RenderContext,
    port: impl FramePort + Send + 'static,
    exchange: Arc<Exchange>,
    wake: Wake,
) -> io::Result<JoinHandle<()>> {
    thread::Builder::new()
        .name("video frames".into())
        .spawn(move || run(mpv, port, &exchange, &wake))
}

fn run(mut mpv: RenderContext, mut port: impl FramePort, exchange: &Exchange, wake: &Wake) {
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
        let result = port.draw(&mut mpv, &target.gpu, target.size);
        drawn = Some(target);
        match result {
            Ok(frame) => {
                failed = false;
                let mut state = exchange.lock();
                if state.open {
                    state.latest = Some(frame);
                    drop(state);
                    wake();
                }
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
