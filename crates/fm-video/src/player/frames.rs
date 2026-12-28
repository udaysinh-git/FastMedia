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

/// The curve of the brightness in the words of mpv.
const CURVE: &str = "video-params/gamma";

const FAILED: &str = "the way over the GPU has failed before";

fn is_hdr(curve: &str) -> bool {
    matches!(curve, "pq" | "hlg")
}

/// What the settings allow on the GPU.
struct Wanted {
    films: bool,
    /// The two ways map the brightness differently, and people know the one of main memory.
    hdr: bool,
}

/// Why a film does not take the GPU even if there is a good one.
fn refusal(frames: Frames, wanted: Wanted, is_hdr: bool) -> Option<&'static str> {
    match frames {
        Frames::Gpu => None,
        Frames::Memory => Some("asked for"),
        Frames::Automatic | Frames::AnyGpu if !wanted.films => Some("turned off in the settings"),
        Frames::Automatic | Frames::AnyGpu if is_hdr && !wanted.hdr => {
            Some("HDR films stay in main memory unless the settings say otherwise")
        }
        Frames::Automatic | Frames::AnyGpu => None,
    }
}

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
    /// Whether the open film is HDR. `None` until mpv has seen its format.
    is_hdr: Option<bool>,
    /// Why the frames take this way, for the log.
    reason: String,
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
            is_hdr: None,
            reason: String::new(),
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
        session.way.is_hdr = None;
        if session.way.thread.is_some() && is_song {
            session.way.reason = "a song keeps the way of the file before".into();
            return Ok(());
        }
        let gpu = if is_song {
            Err("songs have no use for the GPU")
        } else {
            self.gpu_for_films(session)
        };
        let generation = gpu.as_ref().ok().map(|gpu| gpu.generation);
        if session.way.thread.is_none() || generation != session.way.generation {
            return self.go(session, gpu);
        }
        if let Err(reason) = gpu
            // The error says more.
            && reason != FAILED
        {
            reason.clone_into(&mut session.way.reason);
        }
        report(self.set_decoder(session), "hwdec");
        Ok(())
    }

    /// Lets the frames of a new film through once its format is known, and before that takes HDR
    /// films to main memory. `is_late` when the film plays and the format has to be there.
    pub(super) fn check_format(&self, session: &mut Session, is_late: bool) {
        if session.way.is_hdr.is_some() {
            return;
        }
        let curve = match session.mpv.handle().get(CURVE, Format::Text) {
            Value::Text(curve) => curve,
            _ if is_late => "unknown".to_owned(),
            _ => return,
        };
        session.way.is_hdr = Some(is_hdr(&curve));
        if session.way.path() == FramePath::Gpu
            && let Err(reason) = self.gpu_for_films(session)
        {
            self.change_way(session, Err(reason));
        }
        let Way { reason, told, .. } = &session.way;
        let path = session.way.path();
        tracing::info!(?path, reason, curve, decoder = told, "the way of a film");
        if self.shared.is_current(session.serial) {
            self.shared.exchange.set_open(true);
        }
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
        self.change_way(session, gpu);
    }

    /// While a file is open. It goes on where it was.
    fn change_way(&self, session: &mut Session, gpu: Result<GpuContext, &'static str>) {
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

    /// The device of the window when films can stay on it, or why they cannot.
    fn gpu_for_films(&self, session: &Session) -> Result<GpuContext, &'static str> {
        let exchange = &self.shared.exchange;
        let frames = exchange.frames();
        if !interop::EXISTS {
            return Err("this system has no other way");
        }
        let wanted = Wanted {
            films: tune::FILMS_ON_GPU.is_on(),
            hdr: tune::HDR_ON_GPU.is_on(),
        };
        if let Some(reason) = refusal(frames, wanted, session.way.is_hdr == Some(true)) {
            return Err(reason);
        }
        let gpu = exchange
            .gpu_within(GPU_WITHIN, || self.shared.is_current(session.serial))
            .ok_or("the window has no device yet")?;
        if gpu.caps.backend != wgpu::Backend::Dx12 {
            Err("the window is not drawn with Direct3D 12")
        } else if gpu.caps.software && !matches!(frames, Frames::Gpu | Frames::AnyGpu) {
            Err("the GPU is only software")
        } else if gpu.is_lost() {
            Err("the device is lost")
        } else if session.way.failed == Some(gpu.generation) {
            Err(FAILED)
        } else {
            Ok(gpu)
        }
    }

    /// Takes the way over the GPU with a device, and falls back to main memory.
    fn go(
        &self,
        session: &mut Session,
        gpu: Result<GpuContext, &'static str>,
    ) -> Result<(), String> {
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
        let on_gpu = gpu.map_err(str::to_owned).and_then(|gpu| {
            let opened = self.open_shared(&handle, &gpu);
            opened
                .map(|opened| (gpu.generation, opened))
                .map_err(|error| {
                    tracing::warn!(error, "films go through main memory");
                    session.way.failed = Some(gpu.generation);
                    error
                })
        });
        let (context, port): (_, Box<dyn FramePort + Send>) = match on_gpu {
            Ok((generation, (context, port))) => {
                session.way.generation = Some(generation);
                "a GPU that can show films".clone_into(&mut session.way.reason);
                (context, port)
            }
            Err(reason) => {
                session.way.reason = reason;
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
    fn hdr_films_need_a_setting_of_their_own() {
        let ask = |frames, films, hdr, is_hdr| {
            let refused = refusal(frames, Wanted { films, hdr }, is_hdr);
            refused.is_none()
        };
        assert!(is_hdr("pq") && is_hdr("hlg") && !is_hdr("bt.1886"));
        assert!(ask(Frames::Automatic, true, false, false));
        assert!(!ask(Frames::Automatic, true, false, true));
        assert!(ask(Frames::Automatic, true, true, true));
        assert!(!ask(Frames::Automatic, false, true, true));
        assert!(!ask(Frames::Automatic, false, true, false));
        assert!(ask(Frames::Gpu, false, false, true));
        assert!(!ask(Frames::Memory, true, true, false));
    }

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
