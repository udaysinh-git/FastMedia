use std::path::Path;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use fm_core::{ByteSource, Cancel, VfsError};
use fm_gpu::GpuContext;
use fm_mpv_sys::Handle;
use fm_scene::SurfaceFrame;

use crate::port::{Exchange, FrameReport, Frames};

mod command;
mod control;
mod frames;
mod playback;
mod stream;
mod watch;

pub use command::Command;
use control::Control;
pub use playback::{About, Chapter, Playback, Stage, StreamFacts, Track, TrackKind};

/// Called on any thread when there is a new frame or [`Playback`] has changed in more than its
/// position. Must not block.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// Opens a file that is not on a local disk. Called on a thread of mpv, where it may block.
pub type OpenSource = Arc<dyn Fn(&Cancel) -> Result<Arc<dyn ByteSource>, VfsError> + Send + Sync>;

/// Of the addresses for [`Player::load_source`].
const PROTOCOL: &str = "fastmedia";

/// How long the end of the program waits for mpv.
const LEAVE: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, Default)]
pub struct Options {
    /// More options of mpv, set after ours. Tests choose a silent output with them.
    pub mpv: Vec<(String, String)>,
    /// Properties of mpv whose present value [`Playback::watched`] has. Not for those that change
    /// with every frame: each change wakes the window.
    pub watch: Vec<&'static str>,
}

enum Message {
    Load(u64, File),
    Stop,
    Command(Command),
    Quit,
}

struct File {
    name: Vec<u8>,
    start: Duration,
    source: Option<OpenSource>,
}

/// One player for a window. All methods return at once.
pub struct Player {
    shared: Arc<Shared>,
    messages: Sender<Message>,
    thread: Option<JoinHandle<()>>,
}

struct Shared {
    state: Mutex<State>,
    exchange: Arc<Exchange>,
    wake: Wake,
}

struct State {
    playback: Playback,
    /// Counts the files. What belongs to an older one is ignored.
    serial: u64,
    /// `None` until mpv runs.
    handle: Option<Handle>,
    /// When the last seek began. Until its end the playback has the position it leads to, or a
    /// timeline would jump back for a moment.
    seeking: Option<Instant>,
    /// What [`PROTOCOL`] opens, with its address: the film first, then the files beside it.
    sources: Vec<(Vec<u8>, OpenSource)>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Changes the playback of a file, unless another one was opened meanwhile.
    fn update(&self, serial: u64, change: impl FnOnce(&mut Playback)) {
        let mut state = self.lock();
        if state.serial != serial {
            return;
        }
        let mut before = state.playback.clone();
        change(&mut state.playback);
        before.position = state.playback.position;
        let is_other = before != state.playback;
        drop(state);
        if is_other {
            (self.wake)();
        }
    }

    /// Takes the film of [`PROTOCOL`] and keeps the files that were lent for it.
    fn lend(&self, film: Option<(Vec<u8>, OpenSource)>) {
        let mut state = self.lock();
        let mut sources: Vec<_> = film.into_iter().collect();
        let own = format!("{PROTOCOL}://{}/", state.serial).into_bytes();
        let beside = state.sources.drain(..);
        sources.extend(beside.filter(|(name, _)| name.starts_with(&own)));
        state.sources = sources;
    }

    fn is_current(&self, serial: u64) -> bool {
        self.lock().serial == serial
    }
}

impl Player {
    /// Starts a thread and nothing else. libmpv is loaded with the first file.
    pub fn new(options: Options, wake: Wake) -> std::io::Result<Self> {
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                playback: Playback::new(),
                serial: 0,
                handle: None,
                seeking: None,
                sources: Vec::new(),
            }),
            exchange: Arc::default(),
            wake,
        });
        let (messages, inbox) = channel();
        let thread = {
            let shared = Arc::clone(&shared);
            let run = move || Control { shared, inbox }.run(options);
            thread::Builder::new().name("video".into()).spawn(run)?
        };
        Ok(Self {
            shared,
            messages,
            thread: Some(thread),
        })
    }

    /// Opens a file in place of the last one and plays it.
    pub fn load(&self, file: &Path) {
        self.load_at(file, Duration::ZERO);
    }

    /// The same, but not from the start of the file.
    pub fn load_at(&self, file: &Path, start: Duration) {
        let serial = self.forget(Stage::Opening);
        let name = file_name(file);
        let source = None;
        self.send(Message::Load(
            serial,
            File {
                name,
                start,
                source,
            },
        ));
    }

    /// Plays a file that `open` reads. `extension` helps mpv to know the format.
    pub fn load_source(&self, open: OpenSource, extension: &str, start: Duration) {
        let serial = self.forget(Stage::Opening);
        let is_plain = extension.bytes().all(|byte| byte.is_ascii_alphanumeric());
        let extension = if is_plain { extension } else { "" };
        let file = File {
            name: format!("{PROTOCOL}://{serial}.{extension}").into_bytes(),
            start,
            source: Some(open),
        };
        self.send(Message::Load(serial, file));
    }

    /// An address for a command such as `sub-add`, with a file that `open` reads. It counts for the
    /// file that is open now, and mpv shows the end of it as the name.
    pub fn lend(&self, name: &str, open: OpenSource) -> Vec<u8> {
        let mut state = self.shared.lock();
        let (serial, number) = (state.serial, state.sources.len());
        let address = format!("{PROTOCOL}://{serial}/{number}/{name}").into_bytes();
        state.sources.push((address.clone(), open));
        address
    }

    /// Closes the file. The player stays ready for the next one.
    pub fn stop(&self) {
        self.forget(Stage::Idle);
        self.send(Message::Stop);
    }

    pub fn command(&self, command: Command) {
        if let Command::SeekTo { to, .. } = &command {
            let mut state = self.shared.lock();
            let playback = &mut state.playback;
            if playback.stage == Stage::Ready
                && let Some(length) = playback.duration
                && let Ok(to) = Duration::try_from_secs_f64(to.max(0.0))
            {
                playback.position = to.min(length);
                state.seeking = Some(Instant::now());
            }
        }
        self.send(Message::Command(command));
    }

    pub fn playback(&self) -> Playback {
        self.shared.lock().playback.clone()
    }

    /// Asks for frames of this size, in physical pixels and before the turn of the video. Larger
    /// ones than the way of the frames allows are reduced. A paused video is drawn again.
    pub fn set_output(&self, gpu: &GpuContext, size: [u32; 2]) {
        self.shared.exchange.set_target(gpu, size);
    }

    /// Tells the device of the window as early as possible, so that a film can stay on it. The
    /// frames themselves begin with [`Player::set_output`].
    pub fn set_gpu(&self, gpu: &GpuContext) {
        self.shared.exchange.set_gpu(gpu);
    }

    /// Which way the frames take from the next film on.
    pub fn set_frames(&self, frames: Frames) {
        self.shared.exchange.set_frames(frames);
    }

    /// What the frames of the open file have cost so far.
    pub fn report(&self) -> FrameReport {
        self.shared.exchange.report()
    }

    /// Lets the next frame on the GPU fail, to see how the film goes on.
    #[doc(hidden)]
    pub fn break_frames(&self) {
        self.shared.exchange.break_next();
    }

    /// The newest frame of the open file.
    pub fn frame(&self) -> Option<SurfaceFrame> {
        self.shared.exchange.latest()
    }

    fn forget(&self, stage: Stage) -> u64 {
        let mut state = self.shared.lock();
        state.serial += 1;
        state.seeking = None;
        state.playback = Playback {
            stage,
            volume: state.playback.volume,
            muted: state.playback.muted,
            frames: state.playback.frames,
            watched: Arc::clone(&state.playback.watched),
            refused: Arc::clone(&state.playback.refused),
            ..Playback::new()
        };
        let serial = state.serial;
        drop(state);
        self.shared.exchange.set_open(false);
        serial
    }

    fn send(&self, message: Message) {
        // The thread is there until the player goes.
        let _ = self.messages.send(message);
        let handle = self.shared.lock().handle.clone();
        if let Some(handle) = handle {
            handle.wakeup();
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.forget(Stage::Idle);
        self.send(Message::Quit);
        let Some(thread) = self.thread.take() else {
            return;
        };
        let start = Instant::now();
        while !thread.is_finished() {
            if start.elapsed() > LEAVE {
                tracing::warn!("mpv does not end");
                return;
            }
            thread::sleep(Duration::from_millis(2));
        }
        if thread.join().is_err() {
            tracing::error!("the thread of the player has panicked");
        }
    }
}

/// A path as mpv takes it, also for [`Command::Run`]: UTF-8 on Windows and the plain bytes
/// elsewhere.
pub fn file_name(file: &Path) -> Vec<u8> {
    #[cfg(unix)]
    {
        std::os::unix::ffi::OsStrExt::as_bytes(file.as_os_str()).to_vec()
    }
    #[cfg(not(unix))]
    {
        // mpv turns `/` into `\`, and its answer is compared with this name.
        let file: std::path::PathBuf = file.components().collect();
        file.to_string_lossy().into_owned().into_bytes()
    }
}
