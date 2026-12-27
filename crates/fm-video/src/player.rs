use std::path::Path;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use fm_core::Orientation;
use fm_gpu::GpuContext;
use fm_mpv_sys::{Error, Event, Format, Handle, Library, Mpv, RenderContext, Value};
use fm_scene::SurfaceFrame;

use crate::port::{self, Exchange};
use crate::software::SoftwarePort;

/// Called on any thread when there is a new frame or [`Playback`] has changed in more than its
/// position. Must not block.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// How long the end of the program waits for mpv.
const LEAVE: Duration = Duration::from_secs(2);

/// Set before the start of mpv, in this order.
const OPTIONS: &[(&str, &str)] = &[
    ("config", "no"),
    ("terminal", "no"),
    ("load-scripts", "no"),
    ("ytdl", "no"),
    ("osc", "no"),
    ("osd-level", "0"),
    ("input-default-bindings", "no"),
    ("input-media-keys", "no"),
    ("audio-client-name", "FastMedia"),
    ("vo", "libmpv"),
    ("hwdec", "auto-copy"),
    ("idle", "yes"),
    // The last frame stays at the end.
    ("keep-open", "yes"),
    // The view asks for frames of the right shape, and rounding must not add black lines.
    ("keepaspect", "no"),
    // Frames arrive when they are due and not a little earlier.
    ("video-timing-offset", "0"),
    // Without a sound device films play silently, and music runs on.
    ("audio-fallback-to-null", "yes"),
    (
        "reset-on-next-file",
        "pause,speed,loop-file,ab-loop-a,ab-loop-b,audio-delay,sub-delay",
    ),
];

#[derive(Clone, Debug, Default)]
pub struct Options {
    /// More options of mpv, set after ours. Tests choose a silent output with them.
    pub mpv: Vec<(String, String)>,
}

/// What the player does at the moment, for the controller and the view.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Playback {
    pub stage: Stage,
    pub paused: bool,
    /// The file has reached its end and shows its last frame. [`Command::TogglePause`] starts it
    /// from the beginning.
    pub ended: bool,
    /// Follows the sound. Nobody is woken for it, so a timeline has to ask while it is visible.
    pub position: Duration,
    /// `None` while it is unknown, and for live streams.
    pub duration: Option<Duration>,
    /// Displayed size of the video before `orientation` is applied. `None` for sound alone.
    pub size: Option<[u32; 2]>,
    /// To be applied when a frame is drawn, since the frames are not turned.
    pub orientation: Orientation,
    /// In percent. The scale of mpv: 100 is the volume of the file.
    pub volume: f32,
    pub muted: bool,
    pub speed: f32,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum Stage {
    /// No file is open.
    #[default]
    Idle,
    Opening,
    Ready,
    /// The reason, in the words of mpv or about its library.
    Failed(Arc<str>),
}

impl Playback {
    fn new() -> Self {
        Self {
            volume: 100.0,
            speed: 1.0,
            ..Self::default()
        }
    }

    /// Time passes and nothing stands still.
    pub fn is_playing(&self) -> bool {
        self.stage == Stage::Ready && !self.paused && !self.ended
    }

    /// The size on screen at 100%, after the turn.
    pub fn upright_size(&self) -> Option<[u32; 2]> {
        let [width, height] = self.size?;
        Some(match self.orientation {
            Orientation::Rotate90 | Orientation::Rotate270 => [height, width],
            _ => [width, height],
        })
    }
}

/// Seconds count from the start of the file, or from the current position in `Seek`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command {
    TogglePause,
    Pause(bool),
    /// `exact` finds the very frame, which is slower than the nearest key frame.
    Seek {
        by: f64,
        exact: bool,
    },
    SeekTo {
        to: f64,
        exact: bool,
    },
    /// Shows the next frame, or the one before, and pauses.
    Frame {
        back: bool,
    },
    Chapter(i32),
    MultiplySpeed(f64),
    SetSpeed(f64),
    /// In percent.
    AddVolume(f64),
    SetVolume(f64),
    ToggleMute,
    NextAudio,
    NextSubtitle {
        back: bool,
    },
    ToggleSubtitles,
    /// In seconds.
    AddSubtitleDelay(f64),
    AddAudioDelay(f64),
    ToggleLoop,
    /// Sets the start of a loop, then its end, then removes both.
    LoopPoint,
}

enum Message {
    Load(u64, Vec<u8>),
    Stop,
    Command(Command),
    Quit,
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
            }),
            exchange: Arc::default(),
            wake,
        });
        let (messages, inbox) = channel();
        let thread = {
            let shared = Arc::clone(&shared);
            let run = move || Control { shared, inbox }.run(&options);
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
        let serial = self.forget(Stage::Opening);
        // mpv takes UTF-8 on Windows and the plain bytes elsewhere.
        #[cfg(unix)]
        let name = std::os::unix::ffi::OsStrExt::as_bytes(file.as_os_str()).to_vec();
        #[cfg(not(unix))]
        let name = file.to_string_lossy().into_owned().into_bytes();
        self.send(Message::Load(serial, name));
    }

    /// Closes the file. The player stays ready for the next one.
    pub fn stop(&self) {
        self.forget(Stage::Idle);
        self.send(Message::Stop);
    }

    pub fn command(&self, command: Command) {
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

    /// The newest frame of the open file.
    pub fn frame(&self) -> Option<SurfaceFrame> {
        self.shared.exchange.latest()
    }

    fn forget(&self, stage: Stage) -> u64 {
        let mut state = self.shared.lock();
        state.serial += 1;
        state.playback = Playback {
            stage,
            volume: state.playback.volume,
            muted: state.playback.muted,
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

/// The properties that are watched. The number of one is its index here.
const WATCHED: [(&str, Format); 10] = [
    ("time-pos", Format::Float),
    ("duration", Format::Float),
    ("pause", Format::Flag),
    ("eof-reached", Format::Flag),
    ("video-params/dw", Format::Int),
    ("video-params/dh", Format::Int),
    ("video-params/rotate", Format::Int),
    ("volume", Format::Float),
    ("mute", Format::Flag),
    ("speed", Format::Float),
];

/// The thread that talks to mpv.
struct Control {
    shared: Arc<Shared>,
    inbox: Receiver<Message>,
}

struct Session {
    mpv: Mpv,
    /// Of the file that mpv was told to open last.
    serial: u64,
    name: Vec<u8>,
    /// Its events have begun. Until then they belong to the file before it.
    started: bool,
    size: [i64; 2],
}

impl Control {
    fn run(&self, options: &Options) {
        // Commands before the first file have nothing to act on.
        while let Ok(message) = self.inbox.recv() {
            match message {
                Message::Quit => return,
                Message::Load(serial, name) => match self.open(options) {
                    Ok((mpv, frames)) => {
                        self.shared.lock().handle = Some(mpv.handle().clone());
                        let mut session = Session {
                            mpv,
                            serial,
                            name: Vec::new(),
                            started: false,
                            size: [0; 2],
                        };
                        self.load(&mut session, serial, name);
                        self.play(&mut session);
                        self.shared.exchange.quit();
                        self.shared.lock().handle = None;
                        // It owns the render context, which goes before the player.
                        if frames.join().is_err() {
                            tracing::error!("the thread of the frames has panicked");
                        }
                        return;
                    }
                    Err(reason) => {
                        tracing::warn!(reason, "no video and no sound");
                        self.shared.update(serial, |playback| {
                            playback.stage = Stage::Failed(reason.as_str().into());
                        });
                    }
                },
                Message::Stop | Message::Command(_) => {}
            }
        }
    }

    fn open(&self, options: &Options) -> Result<(Mpv, JoinHandle<()>), String> {
        let library = Library::get().map_err(|error| error.to_string())?;
        let mpv = Mpv::create(library).ok_or("mpv does not start")?;
        let handle = mpv.handle();
        let ours = OPTIONS.iter().copied();
        let more = options.mpv.iter();
        for (name, value) in ours.chain(more.map(|(name, value)| (name.as_str(), value.as_str()))) {
            // Builds differ in the parts they contain.
            if let Err(error) = handle.set_option(name, value) {
                tracing::debug!(name, value, %error, "mpv does not take an option");
            }
        }
        let failed = |error: Error| format!("mpv does not start: {error}");
        if let Err(error) = handle.request_log("warn") {
            tracing::debug!(%error, "mpv gives no messages");
        }
        handle.initialize().map_err(failed)?;
        for (number, (name, format)) in (0..).zip(WATCHED) {
            handle.observe(number, name, format).map_err(failed)?;
        }
        let exchange = Arc::clone(&self.shared.exchange);
        let context = {
            let exchange = Arc::clone(&exchange);
            RenderContext::software(handle, move || exchange.updated()).map_err(failed)?
        };
        let wake = Arc::clone(&self.shared.wake);
        let frames = port::start(context, SoftwarePort::default(), exchange, wake);
        let frames = frames.map_err(|error| error.to_string())?;
        Ok((mpv, frames))
    }

    fn play(&self, session: &mut Session) {
        loop {
            loop {
                match self.inbox.try_recv() {
                    Ok(Message::Load(serial, name)) => self.load(session, serial, name),
                    Ok(Message::Stop) => {
                        session.started = false;
                        session.name.clear();
                        report(session.mpv.handle().command(&[b"stop"]), "stop");
                    }
                    Ok(Message::Command(command)) => self.command(session, command),
                    Ok(Message::Quit) | Err(TryRecvError::Disconnected) => return,
                    Err(TryRecvError::Empty) => break,
                }
            }
            let event = session.mpv.wait_event();
            if event == Event::Shutdown {
                return;
            }
            self.event(session, event);
        }
    }

    fn load(&self, session: &mut Session, serial: u64, name: Vec<u8>) {
        if !self.shared.is_current(serial) {
            return;
        }
        session.serial = serial;
        session.started = false;
        session.size = [0; 2];
        let result = session
            .mpv
            .handle()
            .command(&[b"loadfile", &name, b"replace"]);
        session.name = name;
        if let Err(error) = result {
            self.fail(session, &error.to_string());
        }
    }

    fn fail(&self, session: &Session, reason: &str) {
        tracing::warn!(reason, "a file does not play");
        self.shared.update(session.serial, |playback| {
            playback.stage = Stage::Failed(reason.into());
        });
    }

    fn event(&self, session: &mut Session, event: Event) {
        let handle = session.mpv.handle();
        match event {
            Event::StartFile => {
                // Files that are opened in quick succession begin one after the other.
                let path = handle.get("path", Format::Text);
                let wanted = String::from_utf8_lossy(&session.name);
                session.started = matches!(path, Value::Text(path) if path == wanted);
            }
            Event::Log {
                level,
                prefix,
                text,
            } => tracing::debug!(level, prefix, "mpv: {text}"),
            _ if !session.started => {
                // These do not belong to a file.
                if let Event::Property(number @ 7..=8, value) = event {
                    self.changed(session, number, &value);
                }
            }
            Event::FileLoaded => {
                self.refresh(session);
                self.shared.update(session.serial, |playback| {
                    playback.stage = Stage::Ready;
                });
                if self.shared.is_current(session.serial) {
                    self.shared.exchange.set_open(true);
                }
            }
            Event::EndFile(Some(error)) => {
                session.started = false;
                self.fail(session, &error.to_string());
            }
            // An unchanged value is not reported again for the next file.
            Event::VideoReconfig | Event::PlaybackRestart => self.refresh(session),
            Event::Property(number, value) => self.changed(session, number, &value),
            _ => {}
        }
    }

    fn refresh(&self, session: &mut Session) {
        for (number, (name, format)) in (0..).zip(WATCHED) {
            let value = session.mpv.handle().get(name, format);
            self.changed(session, number, &value);
        }
    }

    fn changed(&self, session: &mut Session, number: u64, value: &Value) {
        let time = |seconds: f64| Duration::try_from_secs_f64(seconds.max(0.0)).ok();
        let size = &mut session.size;
        self.shared
            .update(session.serial, |playback| match (number, value) {
                (0, Value::Float(at)) => playback.position = time(*at).unwrap_or_default(),
                (1, Value::Float(length)) => playback.duration = time(*length),
                (1, _) => playback.duration = None,
                (2, Value::Flag(paused)) => playback.paused = *paused,
                (3, value) => playback.ended = *value == Value::Flag(true),
                (4 | 5, Value::Int(side)) => {
                    size[number as usize - 4] = *side;
                    let sides = size.map(|side| u32::try_from(side).unwrap_or(0));
                    if !sides.contains(&0) {
                        playback.size = Some(sides);
                    }
                }
                (6, Value::Int(degrees)) => {
                    playback.orientation = match degrees {
                        90 => Orientation::Rotate90,
                        180 => Orientation::Rotate180,
                        270 => Orientation::Rotate270,
                        _ => Orientation::Normal,
                    };
                }
                (7, Value::Float(volume)) => playback.volume = *volume as f32,
                (8, Value::Flag(muted)) => playback.muted = *muted,
                (9, Value::Float(speed)) => playback.speed = *speed as f32,
                _ => {}
            });
    }

    fn command(&self, session: &Session, command: Command) {
        let handle = session.mpv.handle();
        let run = |args: &[&str]| {
            let args: Vec<&[u8]> = args.iter().map(|arg| arg.as_bytes()).collect();
            report(handle.command(&args), "command");
        };
        let number = |value: f64| format!("{value:.6}");
        let mode = |exact: bool, whence: &str| {
            let precision = if exact { "exact" } else { "keyframes" };
            format!("{whence}+{precision}")
        };
        match command {
            Command::TogglePause => {
                if handle.get("eof-reached", Format::Flag) == Value::Flag(true) {
                    run(&["seek", "0", "absolute"]);
                    report(handle.set("pause", "no"), "pause");
                } else {
                    run(&["cycle", "pause"]);
                }
            }
            Command::Pause(paused) => {
                report(
                    handle.set("pause", if paused { "yes" } else { "no" }),
                    "pause",
                );
            }
            Command::Seek { by, exact } => run(&["seek", &number(by), &mode(exact, "relative")]),
            Command::SeekTo { to, exact } => {
                run(&["seek", &number(to.max(0.0)), &mode(exact, "absolute")]);
            }
            Command::Frame { back: false } => run(&["frame-step"]),
            Command::Frame { back: true } => run(&["frame-back-step"]),
            Command::Chapter(by) => run(&["add", "chapter", &by.to_string()]),
            Command::MultiplySpeed(by) => run(&["multiply", "speed", &number(by)]),
            Command::SetSpeed(to) => report(handle.set("speed", &number(to)), "speed"),
            Command::AddVolume(by) => run(&["add", "volume", &number(by)]),
            Command::SetVolume(to) => report(handle.set("volume", &number(to)), "volume"),
            Command::ToggleMute => run(&["cycle", "mute"]),
            Command::NextAudio => run(&["cycle", "audio"]),
            Command::NextSubtitle { back } => {
                run(&["cycle", "sub", if back { "down" } else { "up" }]);
            }
            Command::ToggleSubtitles => run(&["cycle", "sub-visibility"]),
            Command::AddSubtitleDelay(by) => run(&["add", "sub-delay", &number(by)]),
            Command::AddAudioDelay(by) => run(&["add", "audio-delay", &number(by)]),
            Command::ToggleLoop => run(&["cycle-values", "loop-file", "inf", "no"]),
            Command::LoopPoint => run(&["ab-loop"]),
        }
    }
}

/// Such errors are normal, for example a seek while no file is open.
fn report(result: Result<(), Error>, what: &str) {
    if let Err(error) = result {
        tracing::debug!(%error, what, "mpv refuses");
    }
}
