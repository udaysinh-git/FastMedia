//! One picture of a film for its thumbnail.
//!
//! Each worker is a thread with an mpv of its own, which has nothing to do with the one that plays:
//! no sound, no subtitles, decoding on the CPU and only at key frames. It starts with the first film
//! and ends when nobody has asked for a while.

use std::path::Path;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use fm_core::trace::{self, Stage};
use fm_core::tune;
use fm_core::{Alpha, ByteSource, Cancel, MediaKind, Orientation, PixelBuf, PixelFormat, Size};
use fm_mpv_sys::{Error, Event, Format, Handle, Library, Mpv, RenderContext, Stream, Value};

use crate::player::file_name;
use crate::software::Colors;
use crate::tone::FrameMapper;

/// How long a worker keeps its mpv without work.
const IDLE: Duration = Duration::from_secs(10);
/// For one file.
const MOST: Duration = Duration::from_secs(10);
/// For the way to a second place in the film.
const SECOND: Duration = Duration::from_secs(2);
/// Between two looks at events, frames and `Cancel`.
const TICK: Duration = Duration::from_millis(4);
/// How long the end of the program waits for a worker.
const LEAVE: Duration = Duration::from_secs(2);

/// Films often begin with black, and a second try follows when the usual place is black too.
const SECOND_PLACE: &[u8] = b"25";
/// Of the brightest channel of a black pixel, out of 255.
const BLACK: u8 = 20;

/// For files that somebody else reads.
const PROTOCOL: &str = "fastmedia";

/// Set before the start of mpv. Builds differ in the parts they contain, so any may fail.
const OPTIONS: &[(&str, &str)] = &[
    ("config", "no"),
    ("terminal", "no"),
    ("load-scripts", "no"),
    ("ytdl", "no"),
    ("osc", "no"),
    ("osd-level", "0"),
    ("input-default-bindings", "no"),
    ("input-media-keys", "no"),
    ("vo", "libmpv"),
    ("ao", "null"),
    ("aid", "no"),
    ("sid", "no"),
    ("sub-auto", "no"),
    ("audio-file-auto", "no"),
    ("cover-art-auto", "no"),
    ("ordered-chapters", "no"),
    ("hwdec", "no"),
    ("vd-lavc-threads", "2"),
    ("vd-lavc-fast", "yes"),
    ("vd-lavc-skiploopfilter", "nonkey"),
    ("sws-scaler", "bilinear"),
    // zimg cuts a large film into columns that fit the cache of the processor. A column may begin
    // or end at an odd pixel, for which mpv ends the whole program with an assertion in `repack.c`.
    ("sws-allow-zimg", "no"),
    ("hr-seek", "no"),
    ("cache", "no"),
    ("demuxer-readahead-secs", "0"),
    ("idle", "yes"),
    ("pause", "yes"),
    ("keep-open", "yes"),
    ("keepaspect", "no"),
    // The software renderer of mpv cuts a film with a quarter turn as if it had turned it, which
    // reaches past the frame and ends the program. mpv must not know of the turn.
    ("video-rotate", "no"),
];

#[derive(Debug, thiserror::Error)]
pub enum ExtractError {
    #[error("cancelled")]
    Cancelled,
    #[error("the file has no picture")]
    NoPicture,
    /// With the last events of mpv.
    #[error("no picture came in time, after {0}")]
    TimedOut(String),
    #[error("{0}")]
    Failed(String),
}

impl From<Error> for ExtractError {
    fn from(error: Error) -> Self {
        Self::Failed(error.to_string())
    }
}

/// A picture of a film, or the cover that is stored in the file.
pub struct Still {
    /// `Rgba8` in sRGB, before the turn.
    pub pixels: PixelBuf,
    pub orientation: Orientation,
    /// Displayed size of the film itself, after the turn.
    pub full_size: Size,
    pub duration: Option<Duration>,
}

/// Makes stills on threads of its own. There are as many workers as calls at the same time.
#[derive(Default)]
pub struct Extractor {
    idle: Mutex<Vec<Worker>>,
}

struct Worker {
    requests: Option<Sender<Request>>,
    thread: Option<JoinHandle<()>>,
}

struct Request {
    file: Asked,
    edge: u32,
    cancel: Cancel,
    answer: Sender<Result<Still, ExtractError>>,
    subject: Option<Arc<str>>,
}

/// The file of a request.
#[derive(Clone)]
struct Asked {
    /// For mpv.
    name: Vec<u8>,
    is_song: bool,
    /// What [`PROTOCOL`] reads.
    source: Option<Arc<dyn ByteSource>>,
}

impl Extractor {
    /// Starts nothing. libmpv is loaded with the first file.
    pub fn new() -> Self {
        Self::default()
    }

    /// Waits for a picture with a long edge of `edge`, or smaller for a small film. Returns within a
    /// few milliseconds after `cancel`, unless mpv is still being loaded.
    pub fn still(&self, file: &Path, edge: u32, cancel: &Cancel) -> Result<Still, ExtractError> {
        let is_song = MediaKind::from_name(&file.to_string_lossy()) == MediaKind::Audio;
        let file = Asked {
            name: file_name(file),
            is_song,
            source: None,
        };
        self.ask(&file, edge, cancel)
    }

    /// The same for a file that has no path. `extension` helps mpv to know the format.
    pub fn still_from(
        &self,
        source: Arc<dyn ByteSource>,
        extension: &str,
        is_song: bool,
        edge: u32,
        cancel: &Cancel,
    ) -> Result<Still, ExtractError> {
        let is_plain = extension.bytes().all(|byte| byte.is_ascii_alphanumeric());
        let extension = if is_plain { extension } else { "" };
        let file = Asked {
            name: format!("{PROTOCOL}://file.{extension}").into_bytes(),
            is_song,
            source: Some(source),
        };
        self.ask(&file, edge, cancel)
    }

    fn ask(&self, file: &Asked, edge: u32, cancel: &Cancel) -> Result<Still, ExtractError> {
        let lost = || ExtractError::Failed("a worker for thumbnails has ended".into());
        loop {
            if cancel.is_cancelled() {
                return Err(ExtractError::Cancelled);
            }
            let known = self.lock().pop();
            let is_new = known.is_none();
            let worker = match known {
                Some(worker) => worker,
                None => Worker::start().map_err(|error| ExtractError::Failed(error.to_string()))?,
            };
            let (answer, answers) = channel();
            let request = Request {
                file: file.clone(),
                edge,
                cancel: cancel.clone(),
                answer,
                subject: trace::subject(),
            };
            let requests = worker.requests.as_ref();
            let sent = requests.is_some_and(|to| to.send(request).is_ok());
            match answers.recv() {
                Ok(result) if sent => {
                    self.lock().push(worker);
                    return result;
                }
                // It had just ended by itself.
                _ if !is_new => {}
                _ => return Err(lost()),
            }
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Worker>> {
        self.idle.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Worker {
    fn start() -> std::io::Result<Self> {
        let (requests, inbox) = channel();
        let thread = thread::Builder::new()
            .name("film stills".into())
            .spawn(move || work(&inbox))?;
        Ok(Self {
            requests: Some(requests),
            thread: Some(thread),
        })
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.requests = None;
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
            tracing::error!("a worker for thumbnails has panicked");
        }
    }
}

fn work(inbox: &Receiver<Request>) {
    let mut tool: Option<Tool> = None;
    loop {
        let request = match inbox.recv_timeout(IDLE) {
            Ok(request) => request,
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => return,
        };
        trace::set_subject(request.subject.clone());
        let start = Instant::now();
        let result = match &mut tool {
            Some(tool) => tool.still(&request),
            None => match Tool::open() {
                Ok(opened) => tool.insert(opened).still(&request),
                Err(error) => Err(error),
            },
        };
        let is_stuck = matches!(result, Err(ExtractError::TimedOut(_)));
        if result.is_ok() {
            let took = start.elapsed().as_millis() as u64;
            let file = String::from_utf8_lossy(&request.file.name);
            tracing::debug!(took, %file, "a still");
        }
        // Nobody waits any more when the program ends.
        let _ = request.answer.send(result);
        if is_stuck {
            tool = None;
        } else if let Some(tool) = &mut tool {
            tool.close();
        }
    }
}

struct Tool {
    /// Before the player, which has to end after it.
    frames: RenderContext,
    mpv: Mpv,
    pixels: Vec<u8>,
    source: Arc<Mutex<Option<Arc<dyn ByteSource>>>>,
}

/// A file of [`PROTOCOL`] while mpv reads it.
struct Lent {
    source: Arc<dyn ByteSource>,
    cancel: Cancel,
}

impl Stream for Lent {
    fn size(&self) -> Option<u64> {
        self.source.len()
    }

    fn read(&self, offset: u64, buf: &mut [u8]) -> Option<usize> {
        self.source.read_at(offset, buf, &self.cancel).ok()
    }

    fn cancel(&self) {
        self.cancel.cancel();
    }
}

/// What stops a look at one file.
struct Limit<'a> {
    cancel: &'a Cancel,
    until: Instant,
}

impl Limit<'_> {
    fn check(&self) -> Result<(), ExtractError> {
        if self.cancel.is_cancelled() {
            Err(ExtractError::Cancelled)
        } else if Instant::now() > self.until {
            Err(ExtractError::TimedOut(String::new()))
        } else {
            Ok(())
        }
    }
}

impl Tool {
    fn open() -> Result<Self, ExtractError> {
        let _span = trace::span(Stage::FilmStart);
        let failed = |reason: String| ExtractError::Failed(reason);
        let library = Library::get().map_err(|error| failed(error.to_string()))?;
        let mpv = Mpv::create(library).ok_or_else(|| failed("mpv does not start".into()))?;
        let handle = mpv.handle();
        for (name, value) in OPTIONS {
            if let Err(error) = handle.set_option(name, value) {
                tracing::debug!(name, value, %error, "mpv does not take an option");
            }
        }
        handle.initialize()?;
        let source = Arc::new(Mutex::new(None));
        let lent: Arc<Mutex<Option<Arc<dyn ByteSource>>>> = Arc::clone(&source);
        let open = move |_: &str| -> Option<Box<dyn Stream>> {
            let source = lent
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()?;
            let cancel = Cancel::new();
            Some(Box::new(Lent { source, cancel }))
        };
        handle.add_streams(PROTOCOL, Box::new(open))?;
        // Asked every few milliseconds while a film is open, so nobody has to be woken.
        let frames = RenderContext::software(handle, || ())?;
        Ok(Self {
            frames,
            mpv,
            pixels: Vec::new(),
            source,
        })
    }

    fn still(&mut self, request: &Request) -> Result<Still, ExtractError> {
        let limit = Limit {
            cancel: &request.cancel,
            until: Instant::now() + MOST,
        };
        let Asked {
            name,
            is_song,
            source,
        } = request.file.clone();
        *self.source.lock().unwrap_or_else(PoisonError::into_inner) = source;
        // There is nothing to search for in a song.
        let place = format!("{}%", tune::VIDEO_FRAME_AT.get());
        let start = if is_song { "none" } else { &place };
        self.load(&name, start, "auto", &limit)?;
        let (cover, is_chosen) = self.cover();
        if is_song && cover.is_none() {
            return Err(ExtractError::NoPicture);
        }
        if let Some(cover) = cover.filter(|_| !is_chosen || !is_song) {
            self.close();
            self.load(&name, "none", &cover, &limit)?;
        }
        match self.wait_for_frame(&limit, true) {
            // The place can lie behind the last frame, or the file cannot be searched.
            Err(ExtractError::NoPicture) if cover_is_none(self.cover()) => {
                self.close();
                self.load(&name, "none", "auto", &limit)?;
                self.wait_for_frame(&limit, true)?;
            }
            result => result?,
        }
        let mut still = self.draw(request.edge)?;
        let is_film = self.cover().0.is_none();
        if is_film && still.duration.is_some() && is_black(&still.pixels) {
            let soon = Limit {
                until: limit.until.min(Instant::now() + SECOND),
                ..limit
            };
            let to = [
                b"seek".as_slice(),
                SECOND_PLACE,
                b"absolute-percent+keyframes",
            ];
            let sought = self.mpv.handle().command(&to).map_err(ExtractError::from);
            match sought.and_then(|()| self.wait_for_frame(&soon, false)) {
                Ok(()) => still = self.draw(request.edge)?,
                Err(ExtractError::Cancelled) => return Err(ExtractError::Cancelled),
                Err(error) => tracing::debug!(%error, "a film stays black"),
            }
        }
        Ok(still)
    }

    /// Waits until the file is open. Its first frame may take longer.
    fn load(
        &mut self,
        name: &[u8],
        start: &str,
        track: &str,
        limit: &Limit<'_>,
    ) -> Result<(), ExtractError> {
        let _span = trace::span(Stage::FilmOpen);
        let handle = self.mpv.handle();
        handle.set("start", start)?;
        handle.set("vid", track)?;
        handle.command(&[b"loadfile", name, b"replace"])?;
        let entry = handle.get("playlist/0/id", Format::Int);
        let mut started = false;
        loop {
            limit.check()?;
            match self.mpv.wait_event_for(TICK) {
                Event::StartFile(number) => started = entry == Value::Int(number),
                Event::FileLoaded if started => return Ok(()),
                Event::EndFile(Some(error)) if started => return Err(error.into()),
                Event::EndFile(None) if started => return Err(ExtractError::NoPicture),
                Event::Shutdown => return Err(ExtractError::NoPicture),
                _ => {}
            }
        }
    }

    /// Closes the file, so that nothing of it can be taken for the next one.
    fn close(&mut self) {
        let _span = trace::span(Stage::FilmClose);
        if self.mpv.handle().command(&[b"stop"]).is_err() {
            return;
        }
        let until = Instant::now() + Duration::from_millis(500);
        while Instant::now() < until {
            let idle = self.mpv.handle().get("idle-active", Format::Flag);
            if idle == Value::Flag(true) {
                break;
            }
            if self.frames.update() {
                // mpv waits for its frame to be taken.
                let _ = self.take_frame();
            }
            self.mpv.wait_event_for(TICK);
        }
        while self.mpv.wait_event_for(Duration::ZERO) != Event::None {}
    }

    /// The number of the stored cover, and whether mpv shows it already.
    fn cover(&self) -> (Option<String>, bool) {
        let handle = self.mpv.handle();
        let count = int(handle, "track-list/count").unwrap_or(0).min(100);
        for index in 0..count {
            let flag = |part: &str| {
                let name = format!("track-list/{index}/{part}");
                handle.get(&name, Format::Flag) == Value::Flag(true)
            };
            if flag("albumart")
                && let Some(id) = int(handle, &format!("track-list/{index}/id"))
            {
                return (Some(id.to_string()), flag("selected"));
            }
        }
        (None, false)
    }

    /// `is_first` is false after a search, when an event can still belong to the frame before.
    fn wait_for_frame(&mut self, limit: &Limit<'_>, is_first: bool) -> Result<(), ExtractError> {
        let _span = trace::span(Stage::FilmDecode);
        let mut seen = String::new();
        let mut is_late = false;
        loop {
            limit.check().map_err(|error| match error {
                ExtractError::TimedOut(_) => ExtractError::TimedOut(seen.clone()),
                error => error,
            })?;
            if self.frames.update() {
                return self.take_frame();
            }
            match self.mpv.wait_event_for(TICK) {
                // mpv offers a frame for 0.2 seconds and a cover only once. After that it is still
                // there to be drawn, but `update` does not tell.
                Event::None if is_late => return self.take_frame(),
                Event::PlaybackRestart if is_first => is_late = true,
                Event::EndFile(Some(error)) => return Err(error.into()),
                Event::EndFile(None) | Event::Shutdown => return Err(ExtractError::NoPicture),
                Event::None => {}
                event if seen.len() < 500 => seen.push_str(&format!("{event:?}, ")),
                _ => {}
            }
        }
    }

    /// Draws a tiny copy. mpv answers no question before the frame is taken, so its size is not
    /// known yet. The same frame can be drawn again after that.
    fn take_frame(&mut self) -> Result<(), ExtractError> {
        let mut pixels = [0; 64 * 16];
        Ok(self.frames.draw([16, 16], 64, &mut pixels)?)
    }

    fn draw(&mut self, edge: u32) -> Result<Still, ExtractError> {
        let _span = trace::span(Stage::FilmScale);
        let handle = self.mpv.handle();
        let side = |name: &str| {
            let side = int(handle, name).and_then(|side| u32::try_from(side).ok());
            side.filter(|side| *side > 0).ok_or(ExtractError::NoPicture)
        };
        let full = Size::new(side("video-params/dw")?, side("video-params/dh")?);
        let orientation = match int(handle, "current-tracks/video/demux-rotation") {
            Some(90) => Orientation::Rotate90,
            Some(180) => Orientation::Rotate180,
            Some(270) => Orientation::Rotate270,
            _ => Orientation::Normal,
        };
        let duration = match handle.get("duration", Format::Float) {
            Value::Float(seconds) if seconds > 0.0 => Duration::try_from_secs_f64(seconds).ok(),
            _ => None,
        };
        let size = fitted(full, edge);
        let row = size.width as usize * 4;
        let stride = row.next_multiple_of(64);
        self.pixels.clear();
        self.pixels.resize(stride * size.height as usize, 0);
        self.frames
            .draw([size.width, size.height], stride, &mut self.pixels)?;
        // Without zimg nobody else does it.
        if let Value::Text(gamma) = handle.get("video-params/gamma", Format::Text)
            && let Colors::Hdr(curve) = Colors::new("", &gamma)
        {
            FrameMapper::new(curve).map(&mut self.pixels);
        }
        let mut pixels = PixelBuf::new(PixelFormat::Rgba8, size, Alpha::Opaque)
            .map_err(|error| ExtractError::Failed(error.to_string()))?;
        pixels.color_assumed = false;
        let lines = self.pixels.chunks_exact(stride);
        for (from, to) in lines.zip(pixels.bytes_mut().chunks_exact_mut(row)) {
            to.copy_from_slice(&from[..row]);
            // mpv leaves the fourth byte undefined.
            for pixel in to.as_chunks_mut::<4>().0 {
                pixel[3] = 255;
            }
        }
        Ok(Still {
            pixels,
            orientation,
            full_size: orientation.apply(full),
            duration,
        })
    }
}

fn cover_is_none((cover, _): (Option<String>, bool)) -> bool {
    cover.is_none()
}

fn int(handle: &Handle, name: &str) -> Option<i64> {
    match handle.get(name, Format::Int) {
        Value::Int(value) => Some(value),
        _ => None,
    }
}

/// `size` with a long edge of `edge` or less.
pub(crate) fn fitted(size: Size, edge: u32) -> Size {
    let long = u64::from(size.long_edge());
    if long <= u64::from(edge) {
        return size;
    }
    let side = |side: u32| {
        let scaled = (u64::from(side) * u64::from(edge) + long / 2) / long;
        scaled.max(1) as u32
    };
    Size::new(side(size.width), side(size.height))
}

/// More than 95% of it is as good as black.
fn is_black(pixels: &PixelBuf) -> bool {
    let (all, _) = pixels.bytes().as_chunks::<4>();
    let is_bright = |[r, g, b, _]: &&[u8; 4]| *r.max(g).max(b) > BLACK;
    let bright = all.iter().filter(is_bright).count();
    bright * 20 < all.len()
}
