//! Chooses the way of the frames for each film, and another one when the first fails.
//!
//! mpv has one render context at a time and reads its kind only once. For another kind the video
//! output is closed, the context made anew and the output opened again, and the film goes back to its
//! position. Sound, tracks and pause stay as they are.

use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use fm_core::{MediaKind, tune};
use fm_gpu::{GpuContext, wgpu};
use fm_mpv_sys::{Format, Handle, RenderContext, Value};

use super::control::{Control, Session, report};
use crate::port::{self, Broken, FramePath, FramePort, Frames};
use crate::software::SoftwarePort;
use crate::{interop, player::Command};

/// The window opens its device while the first film loads.
const GPU_WITHIN: Duration = Duration::from_secs(2);

/// The present way, and what mpv decodes with on it.
pub(super) struct Way {
    /// The device of the window for frames on the GPU.
    generation: Option<u64>,
    /// `None` before the first one.
    thread: Option<JoinHandle<()>>,
    /// The device that has failed. It gets no second chance.
    failed: Option<u64>,
    /// The decoder that the settings ask for, in the words of mpv.
    decoder: String,
    /// What mpv was told last.
    told: String,
    /// Filters that work on the processor are in use, or were during this film.
    filters: bool,
    /// The same for the next one.
    keeps_filters: bool,
}

impl Way {
    pub fn new(decoder: String) -> Self {
        Self {
            generation: None,
            thread: None,
            failed: None,
            told: decoder.clone(),
            decoder,
            filters: false,
            keeps_filters: false,
        }
    }

    pub fn path(&self) -> FramePath {
        match self.generation {
            Some(_) => FramePath::Gpu,
            None => FramePath::Memory,
        }
    }

    /// Decoded frames stay on the GPU unless something on the processor needs them.
    fn decoder(&self) -> &str {
        match self.path() {
            FramePath::Memory => &self.decoder,
            FramePath::Gpu if self.decoder == "no" => "no",
            FramePath::Gpu if self.filters => "auto-copy",
            FramePath::Gpu if self.decoder == "auto-copy" => "d3d11va,auto-copy",
            FramePath::Gpu => &self.decoder,
        }
    }

    /// Notes orders that touch the decoder. Returns whether it is its own order.
    pub fn follow(&mut self, command: &Command) -> bool {
        let mut set = |name: &str, value: &str| match name {
            "hwdec" => {
                value.clone_into(&mut self.decoder);
                true
            }
            "vf" => {
                self.keeps_filters = !value.is_empty();
                self.filters |= self.keeps_filters;
                false
            }
            _ => false,
        };
        match command {
            Command::Set { name, value } => set(name, value),
            Command::Run(args) => match args.as_slice() {
                [first, name, value] if first == b"set" => set(
                    &String::from_utf8_lossy(name),
                    &String::from_utf8_lossy(value),
                ),
                [first, ..] if first == b"vf" => {
                    (self.filters, self.keeps_filters) = (true, true);
                    false
                }
                _ => false,
            },
            _ => false,
        }
    }
}

impl Control {
    /// Tells mpv about the decoder when it is another one now.
    pub(super) fn set_decoder(&self, session: &mut Session) -> Result<(), fm_mpv_sys::Error> {
        let wanted = session.way.decoder().to_owned();
        if session.way.told == wanted {
            return Ok(());
        }
        let result = session.mpv.handle().set("hwdec", &wanted);
        session.way.told = wanted;
        result
    }

    /// Before a file opens. The first one needs any way, or mpv has nothing to draw with.
    pub(super) fn choose_way(&self, session: &mut Session, name: &[u8]) -> Result<(), String> {
        let is_song = MediaKind::from_name(&String::from_utf8_lossy(name)) == MediaKind::Audio;
        session.way.filters = session.way.keeps_filters;
        if session.way.thread.is_some() && is_song {
            return Ok(());
        }
        let gpu = self.gpu_for_films(session).filter(|_| !is_song);
        let generation = gpu.as_ref().map(|gpu| gpu.generation);
        if session.way.thread.is_none() || generation != session.way.generation {
            return self.go(session, gpu);
        }
        report(self.set_decoder(session), "hwdec");
        Ok(())
    }

    /// After an error, or when the window has another device.
    pub(super) fn mend_way(&self, session: &mut Session) {
        let Some(broken) = self.shared.exchange.take_broken() else {
            return;
        };
        let Some(generation) = session.way.generation else {
            return;
        };
        if broken == Broken::Failed {
            session.way.failed = Some(generation);
        }
        let gpu = self.gpu_for_films(session);
        let handle = session.mpv.handle().clone();
        let position = handle.get("time-pos", Format::Float);
        if let Err(error) = self.go(session, gpu) {
            tracing::error!(error, "a film has lost its picture");
        }
        // mpv seeks by itself, but from the time of the sound, which is behind that of a paused
        // picture while there is no video output.
        if let Value::Float(at) = position
            && matches!(handle.get("seekable", Format::Flag), Value::Flag(true))
        {
            let to = at.max(0.0).to_string();
            let back = handle.command(&[b"seek", to.as_bytes(), b"absolute+exact"]);
            report(back, "seek");
        }
    }

    /// The device of the window, when films can stay on it.
    fn gpu_for_films(&self, session: &Session) -> Option<GpuContext> {
        let exchange = &self.shared.exchange;
        let frames = exchange.frames();
        let is_wanted = match frames {
            Frames::Automatic => tune::FILMS_ON_GPU.is_on(),
            Frames::Memory => false,
            Frames::Gpu => true,
        };
        if !interop::EXISTS || !is_wanted {
            return None;
        }
        let gpu = exchange.gpu_within(GPU_WITHIN, || self.shared.is_current(session.serial))?;
        let is_real = !gpu.caps.software || frames == Frames::Gpu;
        let is_fit = gpu.caps.backend == wgpu::Backend::Dx12 && is_real && !gpu.is_lost();
        (is_fit && session.way.failed != Some(gpu.generation)).then_some(gpu)
    }

    /// Takes the way over the GPU with a device, and falls back to main memory.
    fn go(&self, session: &mut Session, gpu: Option<GpuContext>) -> Result<(), String> {
        let handle = session.mpv.handle().clone();
        let exchange = &self.shared.exchange;
        let is_change = session.way.thread.is_some();
        if let Some(thread) = session.way.thread.take() {
            // Closes the video output, so that nothing uses the context any more.
            report(handle.set("vo", "null"), "vo");
            exchange.quit();
            if thread.join().is_err() {
                tracing::error!("the thread of the frames has panicked");
            }
        }
        session.way.generation = None;
        let on_gpu = gpu.and_then(|gpu| match self.open_shared(&handle, &gpu) {
            Ok(opened) => Some((gpu, opened)),
            Err(error) => {
                tracing::warn!(error, "films go through main memory");
                session.way.failed = Some(gpu.generation);
                None
            }
        });
        let (context, port): (_, Box<dyn FramePort + Send>) = match on_gpu {
            Some((gpu, (context, port))) => {
                session.way.generation = Some(gpu.generation);
                (context, port)
            }
            None => {
                let updated = Arc::clone(exchange);
                let context = RenderContext::software(&handle, move || updated.updated())
                    .map_err(|error| format!("mpv does not start: {error}"))?;
                (context, Box::new(SoftwarePort::default()))
            }
        };
        let path = session.way.path();
        exchange.renew(path);
        let wakes = handle.clone();
        let thread = port::start(
            context,
            port,
            Arc::clone(exchange),
            Arc::clone(&self.shared.wake),
            move || wakes.wakeup(),
        );
        session.way.thread = Some(thread.map_err(|error| error.to_string())?);
        report(self.set_decoder(session), "hwdec");
        if is_change {
            report(handle.set("vo", "libmpv"), "vo");
        }
        self.shared.lock().playback.frames = path;
        (self.shared.wake)();
        tracing::info!(?path, decoder = session.way.told, "the way of the frames");
        Ok(())
    }

    #[allow(unsafe_code)]
    fn open_shared(
        &self,
        handle: &Handle,
        gpu: &GpuContext,
    ) -> Result<(RenderContext, Box<dyn FramePort + Send>), String> {
        let shared = interop::open(gpu).map_err(|error| error.to_string())?;
        // mpv compiles shaders for each kind of film, and keeps them here for the next time.
        let folder = std::env::temp_dir().join("fastmedia-shaders");
        let kept = handle.set("gpu-shader-cache-dir", &folder.to_string_lossy());
        report(kept, "gpu-shader-cache-dir");
        // All of them load otherwise, also one for Direct3D 9, which many machines refuse with an error.
        let only = handle.set("gpu-hwdec-interop", "d3d11va");
        report(only, "gpu-hwdec-interop");
        // The same primaries and the same edge of the gamut as through main memory. mpv leaves those
        // of BT.601 as they are otherwise, and makes colours paler that BT.709 does not have.
        report(handle.set("target-prim", "bt.709"), "target-prim");
        report(
            handle.set("gamut-mapping-mode", "clip"),
            "gamut-mapping-mode",
        );
        let updated = Arc::clone(&self.shared.exchange);
        // SAFETY: the port keeps the device, which has a lock for its threads. Only the thread of
        // the frames uses the context while mpv draws.
        let context =
            unsafe { RenderContext::direct3d11(handle, shared.device, move || updated.updated()) };
        let context = context.map_err(|error| format!("mpv and Direct3D 11: {error}"))?;
        Ok((context, shared.port))
    }

    /// At the end of the player, before mpv ends.
    pub(super) fn end_way(&self, session: &mut Session) {
        self.shared.exchange.quit();
        if let Some(thread) = session.way.thread.take()
            && thread.join().is_err()
        {
            tracing::error!("the thread of the frames has panicked");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_decoder_follows_the_way_and_the_filters() {
        let mut way = Way::new("auto-copy".into());
        assert_eq!(way.decoder(), "auto-copy");
        way.generation = Some(0);
        assert_eq!(way.decoder(), "d3d11va,auto-copy");
        assert!(!way.follow(&Command::set("vf", "lavfi=[hflip]")));
        assert_eq!(way.decoder(), "auto-copy");
        // The film goes on without another change of the decoder.
        assert!(!way.follow(&Command::set("vf", "")));
        assert_eq!(way.decoder(), "auto-copy");
        assert!(!way.keeps_filters);
        way.filters = false;
        assert!(way.follow(&Command::run(&["set", "hwdec", "no"])));
        assert_eq!(way.decoder(), "no");
        way.generation = None;
        assert!(way.follow(&Command::set("hwdec", "auto-copy")));
        assert_eq!(way.decoder(), "auto-copy");
    }
}
