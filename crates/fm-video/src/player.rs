use std::path::Path;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use fm_core::{ByteSource, Cancel, Orientation, VfsError};
use fm_gpu::GpuContext;
use fm_mpv_sys::{Error, Event, Format, Handle, Library, Mpv, RenderContext, Stream, Value};
use fm_scene::SurfaceFrame;

use crate::port::{self, Exchange};
use crate::software::SoftwarePort;

/// Called on any thread when there is a new frame or [`Playback`] has changed in more than its
/// position. Must not block.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// Opens a file that is not on a local disk. Called on a thread of mpv, where it may block.
pub type OpenSource = Arc<dyn Fn(&Cancel) -> Result<Arc<dyn ByteSource>, VfsError> + Send + Sync>;

/// Of the addresses for [`Player::load_source`].
const PROTOCOL: &str = "fastmedia";

/// How long the end of the program waits for mpv.
const LEAVE: Duration = Duration::from_secs(2);
/// A seek that says nothing for this long has failed.
const SEEK: Duration = Duration::from_secs(1);
/// More tracks or chapters than any menu can show.
const MOST_ENTRIES: i64 = 500;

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
    /// The ends of the A-B loop.
    pub loop_points: [Option<Duration>; 2],
    /// A chosen subtitle track can be hidden all the same.
    pub subtitles_shown: bool,
    pub about: Arc<About>,
}

/// What the file says about itself.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct About {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    /// Sound and subtitles, in the order of the file.
    pub tracks: Vec<Track>,
    pub chapters: Vec<Chapter>,
    /// Pictures and sound, in the order of the file.
    pub streams: Vec<StreamFacts>,
}

/// How a part of the file is stored. What the file does not say is `None`.
#[derive(Clone, Debug, PartialEq)]
pub struct StreamFacts {
    pub is_sound: bool,
    /// The short name of FFmpeg, for instance `h264`.
    pub codec: Option<String>,
    /// Pictures per second.
    pub frame_rate: Option<f64>,
    /// In Hz.
    pub sample_rate: Option<i64>,
    pub channels: Option<i64>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Track {
    pub kind: TrackKind,
    /// Counts from 1 for each kind.
    pub id: i64,
    pub title: Option<String>,
    /// As the file has it, mostly a code of three letters.
    pub language: Option<String>,
    pub chosen: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TrackKind {
    Audio,
    Subtitle,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Chapter {
    pub at: Duration,
    pub title: Option<String>,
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
            subtitles_shown: true,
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
    /// By [`Track::id`].
    SetAudio(i64),
    /// `None` for no subtitles.
    SetSubtitle(Option<i64>),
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

/// A file that mpv reads through [`PROTOCOL`].
struct Reader {
    source: Arc<dyn ByteSource>,
    cancel: Cancel,
}

impl Stream for Reader {
    fn size(&self) -> Option<u64> {
        self.source.len()
    }

    fn read(&self, offset: u64, buf: &mut [u8]) -> Option<usize> {
        let result = self.source.read_at(offset, buf, &self.cancel);
        result
            .inspect_err(|error| tracing::warn!(%error, "a film cannot be read"))
            .ok()
    }

    fn cancel(&self) {
        self.cancel.cancel();
    }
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
    /// What [`PROTOCOL`] opens next, with its address.
    source: Option<(Vec<u8>, OpenSource)>,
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
                seeking: None,
                source: None,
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

    /// Closes the file. The player stays ready for the next one.
    pub fn stop(&self) {
        self.forget(Stage::Idle);
        self.send(Message::Stop);
    }

    pub fn command(&self, command: Command) {
        if let Command::SeekTo { to, .. } = command {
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

/// mpv takes UTF-8 on Windows and the plain bytes elsewhere.
pub(crate) fn file_name(file: &Path) -> Vec<u8> {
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

/// The properties that are watched. The number of one is its index here.
const WATCHED: [(&str, Format); 13] = [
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
    ("ab-loop-a", Format::Float),
    ("ab-loop-b", Format::Float),
    ("sub-visibility", Format::Flag),
];

/// A change in one of these means that [`About`] has to be read again.
const LISTS: [&str; 5] = ["track-list", "aid", "sid", "metadata", "chapter-list"];
/// The number of the first one.
const LISTS_FROM: u64 = 100;

/// The thread that talks to mpv.
struct Control {
    shared: Arc<Shared>,
    inbox: Receiver<Message>,
}

struct Session {
    mpv: Mpv,
    /// Of the file that mpv was told to open last.
    serial: u64,
    /// Its number in the playlist of mpv.
    entry: Option<i64>,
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
                Message::Load(serial, file) => match self.open(options) {
                    Ok((mpv, frames)) => {
                        self.shared.lock().handle = Some(mpv.handle().clone());
                        let mut session = Session {
                            mpv,
                            serial,
                            entry: None,
                            started: false,
                            size: [0; 2],
                        };
                        self.load(&mut session, serial, file);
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
        for (number, name) in (LISTS_FROM..).zip(LISTS) {
            handle.observe(number, name, Format::Text).map_err(failed)?;
        }
        let exchange = Arc::clone(&self.shared.exchange);
        let shared = Arc::clone(&self.shared);
        let source = Box::new(move |address: &str| open_source(&shared, address));
        handle.add_streams(PROTOCOL, source).map_err(failed)?;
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
                    Ok(Message::Load(serial, file)) => self.load(session, serial, file),
                    Ok(Message::Stop) => {
                        session.started = false;
                        session.entry = None;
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

    fn load(&self, session: &mut Session, serial: u64, file: File) {
        if !self.shared.is_current(serial) {
            return;
        }
        session.serial = serial;
        session.started = false;
        session.size = [0; 2];
        let handle = session.mpv.handle();
        let start = match file.start {
            Duration::ZERO => "none".to_owned(),
            start => format!("{:.3}", start.as_secs_f64()),
        };
        report(handle.set("start", &start), "start");
        // Reads ahead, as it does for its own network files.
        let cache = if file.source.is_some() { "yes" } else { "auto" };
        report(handle.set("cache", cache), "cache");
        self.shared.lock().source = file.source.map(|source| (file.name.clone(), source));
        let result = handle.command(&[b"loadfile", &file.name, b"replace"]);
        session.entry = match handle.get("playlist/0/id", Format::Int) {
            Value::Int(entry) => Some(entry),
            _ => None,
        };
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
        match event {
            // Files that are opened in quick succession begin one after the other. A question for the
            // path would come too late for a file that fails at once.
            Event::StartFile(entry) => session.started = session.entry == Some(entry),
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
                self.read_about(session);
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
            Event::VideoReconfig => self.refresh(session),
            Event::PlaybackRestart => {
                self.shared.lock().seeking = None;
                self.refresh(session);
                // The end of a seek. While the file is paused, nobody asks for the new position.
                (self.shared.wake)();
            }
            Event::Property(LISTS_FROM.., _) => self.read_about(session),
            Event::Property(0, _) if self.is_seeking() => {}
            Event::Property(number, value) => self.changed(session, number, &value),
            _ => {}
        }
    }

    fn is_seeking(&self) -> bool {
        let since = self.shared.lock().seeking;
        since.is_some_and(|since| since.elapsed() < SEEK)
    }

    fn read_about(&self, session: &Session) {
        let handle = session.mpv.handle();
        let text = |name: &str| match handle.get(name, Format::Text) {
            Value::Text(text) if !text.trim().is_empty() => Some(text),
            _ => None,
        };
        let int = |name: &str| match handle.get(name, Format::Int) {
            Value::Int(value) => Some(value),
            _ => None,
        };
        let count = |list: &str| {
            let count = int(&format!("{list}/count"));
            count.unwrap_or(0).clamp(0, MOST_ENTRIES)
        };
        let tag = |name: &str| text(&format!("metadata/by-key/{name}"));
        let track = |index: i64| {
            let name = |part: &str| format!("track-list/{index}/{part}");
            let kind = match text(&name("type"))?.as_str() {
                "audio" => TrackKind::Audio,
                "sub" => TrackKind::Subtitle,
                _ => return None,
            };
            Some(Track {
                kind,
                id: int(&name("id"))?,
                title: text(&name("title")),
                language: text(&name("lang")),
                chosen: handle.get(&name("selected"), Format::Flag) == Value::Flag(true),
            })
        };
        let chapter = |index: i64| {
            let name = |part: &str| format!("chapter-list/{index}/{part}");
            let Value::Float(at) = handle.get(&name("time"), Format::Float) else {
                return None;
            };
            Some(Chapter {
                at: Duration::try_from_secs_f64(at.max(0.0)).ok()?,
                title: text(&name("title")),
            })
        };
        let stream = |index: i64| {
            let name = |part: &str| format!("track-list/{index}/{part}");
            let is_sound = match text(&name("type"))?.as_str() {
                "audio" => true,
                "video" => false,
                _ => return None,
            };
            // The cover of an album counts as a video track.
            if handle.get(&name("albumart"), Format::Flag) == Value::Flag(true) {
                return None;
            }
            Some(StreamFacts {
                is_sound,
                codec: text(&name("codec")),
                frame_rate: match handle.get(&name("demux-fps"), Format::Float) {
                    Value::Float(rate) if rate > 0.0 => Some(rate),
                    _ => None,
                },
                sample_rate: int(&name("demux-samplerate")).filter(|rate| *rate > 0),
                channels: int(&name("demux-channel-count")).filter(|count| *count > 0),
            })
        };
        let about = Arc::new(About {
            title: tag("title"),
            artist: tag("artist").or_else(|| tag("album_artist")),
            album: tag("album"),
            tracks: (0..count("track-list")).filter_map(track).collect(),
            chapters: (0..count("chapter-list")).filter_map(chapter).collect(),
            streams: (0..count("track-list")).filter_map(stream).collect(),
        });
        self.shared
            .update(session.serial, |playback| playback.about = about);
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
                (10 | 11, value) => {
                    playback.loop_points[number as usize - 10] = match value {
                        Value::Float(at) => time(*at),
                        _ => None,
                    };
                }
                (12, Value::Flag(shown)) => playback.subtitles_shown = *shown,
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
            Command::SetAudio(id) => report(handle.set("aid", &id.to_string()), "aid"),
            Command::SetSubtitle(id) => {
                let track = id.map_or_else(|| "no".to_owned(), |id| id.to_string());
                report(handle.set("sid", &track), "sid");
                if id.is_some() {
                    report(handle.set("sub-visibility", "yes"), "sub-visibility");
                }
            }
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

/// For [`PROTOCOL`]. A file that was followed by another one is not opened any more.
fn open_source(shared: &Shared, address: &str) -> Option<Box<dyn Stream>> {
    let source = shared.lock().source.clone();
    let (_, open) = source.filter(|(name, _)| name == address.as_bytes())?;
    let cancel = Cancel::new();
    match open(&cancel) {
        Ok(source) => Some(Box::new(Reader { source, cancel })),
        Err(error) => {
            tracing::warn!(%error, "a film cannot be opened");
            None
        }
    }
}

/// Such errors are normal, for example a seek while no file is open.
fn report(result: Result<(), Error>, what: &str) {
    if let Err(error) = result {
        tracing::debug!(%error, what, "mpv refuses");
    }
}
