//! Times of the steps that make a thumbnail, for `fastmedia --bench-thumbs`.
//!
//! Off, a span costs one load of an atomic. On, it is kept in memory until [`take`].

use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::thread::{self, ThreadId};
use std::time::{Duration, Instant};

#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
pub enum Stage {
    /// All of one thumbnail, from the start of the job to its end.
    Thumb,
    /// Finds and opens a file.
    Open,
    Read,
    /// The type of the file and its header.
    Header,
    /// The small picture inside the file.
    Preview,
    Decode,
    Resize,
    /// To sRGB and upright.
    Color,
    /// Into the blocks that the GPU and the store take.
    Pack,
    StoreRead,
    StoreWrite,
    /// A file of the store was opened. Has no length.
    StoreOpen,
    /// Bytes came from the store. Has no length.
    StoreBytes,
    Upload,
    /// Starts mpv.
    FilmStart,
    FilmOpen,
    FilmSeek,
    /// With mpv also the way to the place in the film.
    FilmDecode,
    FilmScale,
    FilmClose,
    /// The way to a decoder in another process and back, with the start of that process.
    Worker,
    /// Thumbnails into textures, on the interface thread. Once for each frame.
    Copy,
}

impl Stage {
    pub const ALL: [Self; 22] = [
        Self::Thumb,
        Self::Open,
        Self::Read,
        Self::Header,
        Self::Preview,
        Self::Decode,
        Self::Resize,
        Self::Color,
        Self::Pack,
        Self::StoreRead,
        Self::StoreWrite,
        Self::StoreOpen,
        Self::StoreBytes,
        Self::Upload,
        Self::FilmStart,
        Self::FilmOpen,
        Self::FilmSeek,
        Self::FilmDecode,
        Self::FilmScale,
        Self::FilmClose,
        Self::Worker,
        Self::Copy,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Thumb => "other",
            Self::Open => "open",
            Self::Read => "read",
            Self::Header => "header",
            Self::Preview => "preview",
            Self::Decode => "decode",
            Self::Resize => "resize",
            Self::Color => "color",
            Self::Pack => "pack",
            Self::StoreRead => "store_read",
            Self::StoreWrite => "store_write",
            Self::StoreOpen => "store_open",
            Self::StoreBytes => "store_bytes",
            Self::Upload => "upload",
            Self::FilmStart => "film_start",
            Self::FilmOpen => "film_open",
            Self::FilmSeek => "film_seek",
            Self::FilmDecode => "film_decode",
            Self::FilmScale => "film_scale",
            Self::FilmClose => "film_close",
            Self::Worker => "worker",
            Self::Copy => "copy",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Event {
    pub stage: Stage,
    /// The file that the thumbnail is for, see [`subject`].
    pub subject: Option<Arc<str>>,
    pub thread: ThreadId,
    pub start: Instant,
    pub took: Duration,
    /// Without the spans inside this one on the same thread.
    pub own: Duration,
    pub bytes: u64,
    /// Why there is no thumbnail.
    pub error: Option<String>,
}

static ON: AtomicBool = AtomicBool::new(false);
static WORKERS: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    static SUBJECT: RefCell<Option<Arc<str>>> = const { RefCell::new(None) };
    /// Time of the spans that have ended inside the current one.
    static INNER: Cell<Duration> = const { Cell::new(Duration::ZERO) };
}

fn events() -> &'static Mutex<Vec<Event>> {
    static EVENTS: OnceLock<Mutex<Vec<Event>>> = OnceLock::new();
    EVENTS.get_or_init(Mutex::default)
}

pub fn set_on(on: bool) {
    ON.store(on, Ordering::Relaxed);
}

pub fn is_on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// Threads of the next engine for thumbnails. 0 leaves it to the engine.
pub fn set_workers(workers: usize) {
    WORKERS.store(workers, Ordering::Relaxed);
}

pub fn workers() -> Option<usize> {
    Some(WORKERS.load(Ordering::Relaxed)).filter(|workers| *workers > 0)
}

/// All events since the last call.
pub fn take() -> Vec<Event> {
    std::mem::take(&mut *events().lock().unwrap_or_else(PoisonError::into_inner))
}

/// The file that this thread works on. Give it to [`set_subject`] on a thread that helps.
pub fn subject() -> Option<Arc<str>> {
    is_on().then(|| SUBJECT.with_borrow(Clone::clone)).flatten()
}

pub fn set_subject(subject: Option<Arc<str>>) {
    if is_on() {
        SUBJECT.set(subject);
    }
}

/// Measures until it is dropped.
#[must_use]
pub struct Span(Option<Open>);

struct Open {
    stage: Stage,
    start: Instant,
    /// `INNER` of the span around this one.
    outer: Duration,
    bytes: u64,
    error: Option<String>,
}

pub fn span(stage: Stage) -> Span {
    Span(is_on().then(|| Open {
        stage,
        start: Instant::now(),
        outer: INNER.replace(Duration::ZERO),
        bytes: 0,
        error: None,
    }))
}

impl Span {
    pub fn add_bytes(&mut self, bytes: u64) {
        if let Some(open) = &mut self.0 {
            open.bytes += bytes;
        }
    }

    pub fn fail(&mut self, error: &dyn std::fmt::Display) {
        if let Some(open) = &mut self.0 {
            open.error = Some(error.to_string());
        }
    }
}

impl Drop for Span {
    fn drop(&mut self) {
        let Some(open) = self.0.take() else {
            return;
        };
        let took = open.start.elapsed();
        let inner = INNER.replace(open.outer + took);
        let event = Event {
            stage: open.stage,
            subject: SUBJECT.with_borrow(Clone::clone),
            thread: thread::current().id(),
            start: open.start,
            took,
            own: took.saturating_sub(inner),
            bytes: open.bytes,
            error: open.error,
        };
        keep(event);
    }
}

/// A step that has just ended and was measured by other means.
pub fn add(stage: Stage, took: Duration) {
    if !is_on() {
        return;
    }
    INNER.set(INNER.get() + took);
    keep(event(stage, took, 0));
}

/// Something that has happened at this moment.
pub fn note(stage: Stage, bytes: u64) {
    if is_on() {
        keep(event(stage, Duration::ZERO, bytes));
    }
}

fn event(stage: Stage, took: Duration, bytes: u64) -> Event {
    let now = Instant::now();
    Event {
        stage,
        subject: SUBJECT.with_borrow(Clone::clone),
        thread: thread::current().id(),
        start: now.checked_sub(took).unwrap_or(now),
        took,
        own: took,
        bytes,
        error: None,
    }
}

fn keep(event: Event) {
    let mut events = events().lock().unwrap_or_else(PoisonError::into_inner);
    events.push(event);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_span_leaves_out_what_is_inside() {
        drop(span(Stage::Open));
        assert!(take().is_empty(), "it is off");
        set_on(true);
        set_subject(Some("a.jpg".into()));
        {
            let _all = span(Stage::Thumb);
            let mut read = span(Stage::Read);
            read.add_bytes(5);
            std::thread::sleep(Duration::from_millis(5));
        }
        set_on(false);
        let events = take();
        let [read, all] = &events[..] else {
            panic!("{events:?}");
        };
        assert_eq!((read.stage, read.bytes), (Stage::Read, 5));
        assert_eq!(all.subject.as_deref(), Some("a.jpg"));
        assert_eq!(all.own, all.took - read.took);
    }
}
