//! The side of the program: a pool of workers, a watch that ends the late ones, and readers that look
//! like any other decoder.

use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::io;
use std::path::PathBuf;
use std::process::Child;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use fm_core::trace::{self, Stage};
use fm_core::{
    AnimInfo, ByteSource, Cancel, Checkpoint, DecodeCtx, DecodeError, DecodeReq, Decoded, FormatId,
    Frame, FrameReader, ImageInfo, ImageReader, Limits, Orientation, PixelBuf, Size,
};

use crate::section::{Area, INPUT, Section};
use crate::system::{self, Guard, Pipe};
use crate::wire::{
    Answer, Ask, FilmAsk, Given, Reply, Request, WireError, WireFile, WireLimits, WireTarget,
    receive, send, short, version,
};

/// How long a worker stays without work.
const IDLE: Duration = Duration::from_secs(30);
/// Jobs of one worker, since libraries may lose memory.
const MOST_JOBS: u32 = 500;
/// For the first answer of a new worker, on a computer that is busy.
const GREETING: Duration = Duration::from_secs(20);
/// After a cancel or the deadline a decoder that looks at them has ended.
const GRACE: Duration = Duration::from_millis(250);
/// After a worker did not start the next one is not tried at once.
const PAUSE: Duration = Duration::from_secs(5);
/// For one read of a server that does not answer, on top of the time for the job.
const LONGEST_READ: Duration = Duration::from_secs(60);
/// Bytes for one read. A decoder that wants more asks again.
const PART: usize = 1 << 20;
/// Pages of the output go back to the system after a larger picture.
#[cfg(target_os = "linux")]
const LARGE: u64 = 8 << 20;

/// Starts workers when they are needed.
pub struct Host {
    shared: Arc<Shared>,
}

/// An open file in a worker.
pub struct Remote {
    /// The name of the decoder.
    pub decoder: String,
    pub reader: Box<dyn ImageReader>,
}

/// A picture of a film or the cover of a song.
pub struct Film {
    pub pixels: PixelBuf,
    pub orientation: Orientation,
    /// Displayed size of the film itself, after the turn.
    pub full_size: Size,
    pub duration: Option<Duration>,
    /// Times for opening, seeking, decoding and scaling.
    pub steps: [Duration; 4],
}

struct Shared {
    program: PathBuf,
    libmpv: Mutex<String>,
    /// Workers that make thumbnails at the same time.
    most_thumbs: usize,
    state: Mutex<State>,
    /// A place for a thumbnail is free.
    free: Condvar,
    /// The watch has something new to look at.
    watch: Condvar,
}

#[derive(Default)]
struct State {
    /// The last one was used last.
    idle: Vec<Worker>,
    thumbs: usize,
    calls: Vec<Call>,
    next: u32,
    is_watched: bool,
    /// The watch looks again at this time.
    looks_at: Option<Instant>,
    /// No worker starts before that.
    paused: Option<Instant>,
}

/// A request that has no answer yet.
struct Call {
    number: u32,
    process: Arc<Process>,
    until: Instant,
    /// What a kill at `until` means.
    reason: u8,
}

const LIVES: u8 = 0;
const LATE: u8 = 1;
const UNWANTED: u8 = 2;

struct Process {
    child: Mutex<Child>,
    killed: AtomicU8,
    _guard: Guard,
}

impl Process {
    fn kill(&self, reason: u8) {
        self.killed.store(reason, Ordering::Release);
        // It may have ended by itself.
        let _ = self.child().kill();
    }

    fn is_alive(&self) -> bool {
        matches!(self.child().try_wait(), Ok(None))
    }

    fn child(&self) -> MutexGuard<'_, Child> {
        self.child.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let mut child = self.child();
        let _ = child.kill();
        // Not a zombie on Unix. It takes no time after a kill.
        let _ = child.wait();
    }
}

struct Worker {
    // Before the process, so that a worker that is not killed can end by itself.
    pipe: Pipe,
    process: Arc<Process>,
    section: Arc<Section>,
    jobs: u32,
    /// Whether it makes thumbnails. It never opens a picture for the user then, since it cannot get
    /// its priority back.
    is_thumb: bool,
    /// The file that it had last. A worker keeps the unpacked pages of an archive.
    file: u64,
    since: Instant,
}

/// Why there is no worker.
enum NoWorker {
    /// The job has ended before one was free.
    Stopped(DecodeError),
    /// None can be started.
    Broken,
}

impl Host {
    /// `program` is `fm-worker`. Nothing starts before the first file.
    pub fn new(program: PathBuf) -> Self {
        let cores = thread::available_parallelism().map_or(2, |count| count.get());
        Self {
            shared: Arc::new(Shared {
                program,
                libmpv: Mutex::default(),
                most_thumbs: cores.clamp(2, 8),
                state: Mutex::default(),
                free: Condvar::new(),
                watch: Condvar::new(),
            }),
        }
    }

    /// The path of libmpv in the settings, for workers that start later.
    pub fn use_libmpv(&self, path: String) {
        *lock(&self.shared.libmpv) = path;
    }

    /// Opens a file in a worker. `None` when no worker can be started.
    pub fn open(
        &self,
        file: &Arc<dyn ByteSource>,
        name: Option<&str>,
        format: FormatId,
        ctx: &DecodeCtx,
    ) -> Option<Result<Remote, DecodeError>> {
        let mut link = Link {
            shared: Arc::clone(&self.shared),
            file: Arc::clone(file),
            name: name.map(short),
            leaves_threads: format == FormatId::Pdf,
            lease: None,
            has_crashed: false,
        };
        let (decoder, info) = match link.open(ctx) {
            Ok(opened) => opened,
            Err(Opening::NoWorker) => return None,
            Err(Opening::Failed(error)) => return Some(Err(error)),
        };
        let reader = Box::new(Reader {
            link,
            info,
            page: 0,
        });
        Some(Ok(Remote { decoder, reader }))
    }

    /// Makes a picture of a film in a worker. `None` when no worker can be started.
    pub fn film(
        &self,
        file: &dyn ByteSource,
        ask: FilmAsk,
        limits: &Limits,
        cancel: &Cancel,
    ) -> Option<Result<Film, DecodeError>> {
        let start = Instant::now();
        let ctx = DecodeCtx::new(cancel, limits);
        let mut lease = match Lease::take(&self.shared, 0, &ctx) {
            Ok(lease) => lease,
            Err(NoWorker::Broken) => return None,
            Err(NoWorker::Stopped(error)) => return Some(Err(error)),
        };
        let about = about(file, None, false);
        let film = lease.call(
            Ask::Film(about, ask),
            Some(file),
            &ctx,
            start,
            |answer, from| match answer {
                Answer::Film(film) => film.film(from),
                _ => Err(DecodeError::Crashed),
            },
        );
        Some(film)
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn about(file: &dyn ByteSource, name: Option<&str>, is_whole: bool) -> WireFile {
    let version = file.version();
    WireFile {
        name: name.map(Into::into),
        len: file.len(),
        size: version.size,
        mtime_ns: version.mtime_ns,
        etag: version.etag.as_deref().map(short),
        is_local: file.local_path().is_some(),
        is_whole,
    }
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    /// Ends the process when there is no answer in time. Until the guard is dropped.
    fn begin(self: &Arc<Self>, process: &Arc<Process>, until: Instant) -> Watched {
        let mut state = self.state();
        // 0 is in the memory of a new worker.
        state.next = state.next.checked_add(1).unwrap_or(1);
        let number = state.next;
        state.calls.push(Call {
            number,
            process: Arc::clone(process),
            until,
            reason: LATE,
        });
        self.look(state, until);
        Watched {
            shared: Arc::clone(self),
            number,
        }
    }

    fn change(self: &Arc<Self>, number: u32, change: impl FnOnce(&mut Call)) {
        let mut state = self.state();
        let call = state.calls.iter_mut().find(|call| call.number == number);
        if let Some(call) = call {
            change(call);
            let until = call.until;
            self.look(state, until);
        }
    }

    /// The watch has to look at `at` or before.
    fn look(self: &Arc<Self>, mut state: MutexGuard<'_, State>, at: Instant) {
        if !state.is_watched {
            let shared = Arc::clone(self);
            let watch = thread::Builder::new().name("worker watch".into());
            state.is_watched = watch.spawn(move || shared.watch()).is_ok();
        } else if state.looks_at.is_none_or(|known| at < known) {
            self.watch.notify_one();
        }
    }

    /// Runs while there are workers.
    fn watch(&self) {
        let mut state = self.state();
        loop {
            let now = Instant::now();
            for call in &state.calls {
                if now >= call.until && call.process.killed.load(Ordering::Acquire) == LIVES {
                    call.process.kill(call.reason);
                }
            }
            let is_old = |worker: &mut Worker| now >= worker.since + IDLE;
            let old: Vec<Worker> = state.idle.extract_if(.., is_old).collect();
            if !old.is_empty() {
                drop(state);
                drop(old);
                state = self.state();
                continue;
            }
            let calls = { state.calls.iter() }
                .filter(|call| call.process.killed.load(Ordering::Acquire) == LIVES)
                .map(|call| call.until);
            let idle = state.idle.iter().map(|worker| worker.since + IDLE);
            let next = calls.chain(idle).min();
            // A call whose process was killed ends soon and needs no watch.
            let Some(next) = next else {
                state.is_watched = false;
                state.looks_at = None;
                return;
            };
            state.looks_at = Some(next);
            let waited = self.watch.wait_timeout(state, next - now);
            state = waited.unwrap_or_else(PoisonError::into_inner).0;
        }
    }
}

struct Watched {
    shared: Arc<Shared>,
    number: u32,
}

impl Drop for Watched {
    fn drop(&mut self) {
        let mut state = self.shared.state();
        state.calls.retain(|call| call.number != self.number);
    }
}

/// A worker for one file.
struct Lease {
    shared: Arc<Shared>,
    /// `None` after it has died.
    worker: Option<Worker>,
    is_thumb: bool,
}

impl Lease {
    fn take(shared: &Arc<Shared>, file: u64, ctx: &DecodeCtx) -> Result<Self, NoWorker> {
        let is_thumb = ctx.limits.thumbnail;
        let mut state = shared.state();
        // The system may have ended one for its memory, and the next file must not pay for that.
        state.idle.retain(|worker| worker.process.is_alive());
        while is_thumb && state.thumbs >= shared.most_thumbs {
            ctx.check().map_err(NoWorker::Stopped)?;
            let waited = shared.free.wait_timeout(state, Duration::from_millis(20));
            state = waited.unwrap_or_else(PoisonError::into_inner).0;
        }
        let find = |file: Option<u64>| {
            let fits = |worker: &Worker| {
                worker.is_thumb == is_thumb && file.is_none_or(|file| worker.file == file)
            };
            state.idle.iter().rposition(fits)
        };
        let worker = find(Some(file)).or_else(|| find(None));
        let worker = worker.map(|place| state.idle.remove(place));
        if worker.is_none() && state.paused.is_some_and(|until| Instant::now() < until) {
            return Err(NoWorker::Broken);
        }
        state.thumbs += usize::from(is_thumb);
        drop(state);
        // From here on the drop gives the place back.
        let mut lease = Self {
            shared: Arc::clone(shared),
            worker,
            is_thumb,
        };
        let worker = match lease.worker.take() {
            Some(worker) => worker,
            None => Worker::start(shared, is_thumb).map_err(|error| {
                let program = shared.program.display();
                tracing::error!(%error, %program, "no worker for decoders");
                shared.state().paused = Some(Instant::now() + PAUSE);
                NoWorker::Broken
            })?,
        };
        let worker = lease.worker.insert(worker);
        worker.file = file;
        worker.jobs += 1;
        Ok(lease)
    }

    /// One request and its answer. `file` is for the parts that the worker asks for, `start` the time
    /// from which on the way to the worker counts.
    fn call<T>(
        &mut self,
        ask: Ask,
        file: Option<&dyn ByteSource>,
        ctx: &DecodeCtx,
        start: Instant,
        take: impl FnOnce(Answer, &Section) -> Result<T, DecodeError>,
    ) -> Result<T, DecodeError> {
        ctx.check()?;
        let worker = self.worker.as_mut().ok_or(DecodeError::Crashed)?;
        let until = ctx.limits.deadline + GRACE;
        let watched = self.shared.begin(&worker.process, until);
        let number = watched.number;
        let (shared, section) = (Arc::clone(&self.shared), Arc::clone(&worker.section));
        let stop = ctx.cancel.on_cancel(move || {
            section.cancelled().store(number, Ordering::Relaxed);
            shared.change(number, |call| {
                call.until = call.until.min(Instant::now() + GRACE);
                call.reason = UNWANTED;
            });
        });
        let request = Request {
            call: number,
            limits: WireLimits::new(ctx.limits),
            ask,
        };
        let mut failure = None;
        let mut read = Duration::ZERO;
        let done = worker.talk(&request, |offset, buf| {
            let begun = Instant::now();
            let given = self.shared.read(file, offset, buf, number, ctx);
            read += begun.elapsed();
            given.map_err(|error| failure = Some(error))
        });
        drop(stop);
        drop(watched);
        let (busy, answer) = match done {
            Ok(done) => done,
            Err(error) => {
                let reason = worker.process.killed.load(Ordering::Acquire);
                let status = worker.process.child().try_wait();
                tracing::warn!(%error, reason, ?status, "a worker has ended");
                self.worker = None;
                return Err(match reason {
                    LATE => DecodeError::TimedOut,
                    UNWANTED => DecodeError::Cancelled,
                    _ => DecodeError::Crashed,
                });
            }
        };
        if worker.process.killed.load(Ordering::Acquire) != LIVES {
            // The answer has come at the last moment.
            self.worker = None;
            return Err(if ctx.cancel.is_cancelled() {
                DecodeError::Cancelled
            } else {
                DecodeError::TimedOut
            });
        }
        let result = match answer {
            Ok(answer) => take(*answer, &worker.section),
            Err(error) => match (error.error(&worker.section), failure) {
                (DecodeError::Source(_), Some(error)) => Err(error),
                (error, _) => Err(error),
            },
        };
        let way = start.elapsed().saturating_sub(busy + read);
        trace::add(Stage::Worker, way);
        if matches!(result, Err(DecodeError::TimedOut | DecodeError::Crashed)) {
            // What the decoder has left behind is not known.
            self.worker = None;
        }
        result
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let mut state = self.shared.state();
        if self.is_thumb {
            state.thumbs -= 1;
            self.shared.free.notify_one();
        }
        let Some(mut worker) = self.worker.take() else {
            return;
        };
        if worker.jobs >= MOST_JOBS {
            drop(state);
            return;
        }
        worker.since = Instant::now();
        let at = worker.since + IDLE;
        state.idle.push(worker);
        self.shared.look(state, at);
    }
}

impl Shared {
    /// A part of the file for the worker. The time for it does not count against the decoder.
    fn read(
        self: &Arc<Self>,
        file: Option<&dyn ByteSource>,
        offset: u64,
        buf: &mut [u8],
        number: u32,
        ctx: &DecodeCtx,
    ) -> Result<usize, DecodeError> {
        let file = file.ok_or(DecodeError::Crashed)?;
        let start = Instant::now();
        let extend = |by: Duration| {
            self.change(number, |call| {
                if call.reason == LATE {
                    call.until += by;
                }
            });
        };
        extend(LONGEST_READ);
        let count = file.read_at(offset, buf, ctx.cancel);
        let rest = LONGEST_READ.saturating_sub(start.elapsed());
        self.change(number, |call| {
            if call.reason == LATE {
                call.until -= rest;
            }
        });
        Ok(count?)
    }
}

impl Worker {
    fn start(shared: &Arc<Shared>, is_thumb: bool) -> io::Result<Self> {
        let begun = Instant::now();
        let section = Arc::new(Section::create()?);
        let (child, guard, pipe, handle) = system::start(&shared.program, &section)?;
        let process = Arc::new(Process {
            child: Mutex::new(child),
            killed: AtomicU8::new(LIVES),
            _guard: guard,
        });
        let mut worker = Self {
            pipe,
            process,
            section,
            jobs: 0,
            is_thumb,
            file: 0,
            since: begun,
        };
        let _watched = shared.begin(&worker.process, begun + GREETING);
        let hello = Request {
            call: 0,
            limits: WireLimits::new(&Limits::for_open()),
            ask: Ask::Hello {
                version: version(),
                section: handle,
                libmpv: lock(&shared.libmpv).clone(),
                is_thumb,
            },
        };
        send(&mut *worker.pipe.write, &hello)?;
        match receive(&mut *worker.pipe.read)? {
            Reply::Ready {
                version: theirs,
                limits,
            } if theirs == version() => {
                let took = begun.elapsed().as_millis() as u64;
                tracing::info!(took, limits, "a worker has started");
                Ok(worker)
            }
            _ => Err(io::Error::other("fm-worker belongs to another version")),
        }
    }

    /// Sends a request and serves the reads of the worker until its answer is there.
    fn talk(
        &mut self,
        request: &Request,
        mut read: impl FnMut(u64, &mut [u8]) -> Result<usize, ()>,
    ) -> io::Result<(Duration, Result<Box<Answer>, WireError>)> {
        send(&mut *self.pipe.write, request)?;
        let mut part = Vec::new();
        loop {
            match receive(&mut *self.pipe.read)? {
                Reply::Done { busy, answer } => return Ok((Duration::from_micros(busy), answer)),
                Reply::Need { offset, len } => {
                    let len = (len as usize).min(PART);
                    if part.len() < len {
                        part.resize(len, 0);
                    }
                    let given = match read(offset, &mut part[..len]) {
                        Ok(count) if count <= len => {
                            let written = self.section.write(Area::Input, 0, &part[..count]);
                            written.map_or(Given::Failed, |()| Given::Bytes(count as u32))
                        }
                        _ => Given::Failed,
                    };
                    send(&mut *self.pipe.write, &given)?;
                }
                Reply::Ready { .. } => return Err(io::ErrorKind::InvalidData.into()),
            }
        }
    }
}

/// A file and the worker that has it open.
struct Link {
    shared: Arc<Shared>,
    file: Arc<dyn ByteSource>,
    name: Option<String>,
    /// The decoder leaves threads behind when it is stopped.
    leaves_threads: bool,
    lease: Option<Lease>,
    /// This file has ended a worker, and does not get another one.
    has_crashed: bool,
}

enum Opening {
    NoWorker,
    Failed(DecodeError),
}

impl Link {
    fn open(&mut self, ctx: &DecodeCtx) -> Result<(String, ImageInfo), Opening> {
        let start = Instant::now();
        let lease = match Lease::take(&self.shared, self.key(), ctx) {
            Ok(lease) => lease,
            Err(NoWorker::Broken) => return Err(Opening::NoWorker),
            Err(NoWorker::Stopped(error)) => return Err(Opening::Failed(error)),
        };
        let whole = self.file.whole().filter(|bytes| bytes.len() <= INPUT);
        if let (Some(bytes), Some(worker)) = (&whole, &lease.worker) {
            let written = worker.section.write(Area::Input, 0, bytes);
            written.ok_or(Opening::Failed(DecodeError::Crashed))?;
        }
        let about = about(&*self.file, self.name.as_deref(), whole.is_some());
        drop(whole);
        self.lease = Some(lease);
        self.call(Ask::Open(about), ctx, start, |answer, _| match answer {
            Answer::Opened { decoder, info } => Ok((decoder, info.info()?)),
            _ => Err(DecodeError::Crashed),
        })
        .map_err(Opening::Failed)
    }

    /// Finds the worker that had this version of the file.
    fn key(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        self.file.version().hash(&mut hasher);
        self.name.hash(&mut hasher);
        self.file.local_path().hash(&mut hasher);
        hasher.finish()
    }

    fn call<T>(
        &mut self,
        ask: Ask,
        ctx: &DecodeCtx,
        start: Instant,
        take: impl FnOnce(Answer, &Section) -> Result<T, DecodeError>,
    ) -> Result<T, DecodeError> {
        let lease = self.lease.as_mut().ok_or(DecodeError::Crashed)?;
        let result = lease.call(ask, Some(&*self.file), ctx, start, take);
        if self.leaves_threads && matches!(result, Err(DecodeError::Cancelled)) {
            lease.worker = None;
        }
        if lease.worker.is_none() {
            self.has_crashed |= matches!(result, Err(DecodeError::Crashed));
            self.lease = None;
        }
        result
    }

    /// Opens the file again when its worker was ended because nobody waited for it.
    fn reopen(&mut self, page: u32, ctx: &DecodeCtx) -> Result<(), DecodeError> {
        if self.lease.is_some() {
            return Ok(());
        }
        if self.has_crashed {
            return Err(DecodeError::Crashed);
        }
        match self.open(ctx) {
            Ok(_) => {}
            Err(Opening::NoWorker) => return Err(DecodeError::Crashed),
            Err(Opening::Failed(error)) => return Err(error),
        }
        if page > 0 {
            self.call(Ask::TurnTo(page), ctx, Instant::now(), |_, _| Ok(()))?;
        }
        Ok(())
    }
}

struct Reader {
    link: Link,
    info: ImageInfo,
    page: u32,
}

impl ImageReader for Reader {
    fn info(&self) -> &ImageInfo {
        &self.info
    }

    fn turn_to(&mut self, page: u32, ctx: &DecodeCtx) -> Result<(), DecodeError> {
        if page == self.page && page == 0 {
            return Ok(());
        }
        self.link.reopen(0, ctx)?;
        self.page = page;
        self.info = self.link.call(
            Ask::TurnTo(page),
            ctx,
            Instant::now(),
            |answer, _| match answer {
                Answer::Info(info) => Ok(info.info()?),
                _ => Err(DecodeError::Crashed),
            },
        )?;
        Ok(())
    }

    fn preview(&mut self, min_edge: u32, ctx: &DecodeCtx) -> Result<Option<Decoded>, DecodeError> {
        self.link.reopen(self.page, ctx)?;
        let ask = Ask::Preview(min_edge);
        self.link
            .call(ask, ctx, Instant::now(), |answer, from| match answer {
                Answer::Picture(None) => Ok(None),
                Answer::Picture(Some(picture)) => picture.picture(from).map(Some),
                _ => Err(DecodeError::Crashed),
            })
    }

    fn decode(&mut self, req: &DecodeReq, ctx: &DecodeCtx) -> Result<Decoded, DecodeError> {
        self.link.reopen(self.page, ctx)?;
        let ask = Ask::Decode {
            page: req.page,
            target: WireTarget::new(req.target),
        };
        self.link
            .call(ask, ctx, Instant::now(), |answer, from| match answer {
                Answer::Picture(Some(picture)) => {
                    #[cfg(target_os = "linux")]
                    let is_large = picture.end() > LARGE;
                    let picture = picture.picture(from);
                    #[cfg(target_os = "linux")]
                    if is_large {
                        from.forget_output();
                    }
                    picture
                }
                _ => Err(DecodeError::Crashed),
            })
    }

    fn frames(mut self: Box<Self>) -> Option<Box<dyn FrameReader>> {
        let (cancel, limits) = (Cancel::new(), Limits::for_open());
        let ctx = DecodeCtx::new(&cancel, &limits);
        self.link.reopen(self.page, &ctx).ok()?;
        let ask = Ask::Frames;
        let info = self
            .link
            .call(ask, &ctx, Instant::now(), |answer, _| match answer {
                Answer::Frames(None) => Ok(None),
                Answer::Frames(Some(info)) => Ok(Some(info.info()?)),
                _ => Err(DecodeError::Crashed),
            });
        let info = info.ok()??;
        Some(Box::new(Frames {
            link: self.link,
            info,
        }))
    }
}

struct Frames {
    link: Link,
    info: AnimInfo,
}

impl FrameReader for Frames {
    fn info(&self) -> &AnimInfo {
        &self.info
    }

    fn next(&mut self, ctx: &DecodeCtx) -> Result<Option<Frame>, DecodeError> {
        let ask = Ask::NextFrame;
        self.link
            .call(ask, ctx, Instant::now(), |answer, from| match answer {
                Answer::Frame(None) => Ok(None),
                Answer::Frame(Some(frame)) => frame.frame(from).map(Some),
                _ => Err(DecodeError::Crashed),
            })
    }

    fn rewind(&mut self) -> Result<(), DecodeError> {
        let (cancel, limits) = (Cancel::new(), Limits::for_open());
        let ctx = DecodeCtx::new(&cancel, &limits);
        self.link
            .call(Ask::Rewind, &ctx, Instant::now(), |_, _| Ok(()))
    }

    fn checkpoint(&self) -> Option<Checkpoint> {
        None
    }

    fn restore(&mut self, _: &Checkpoint) -> Result<(), DecodeError> {
        self.rewind()
    }
}
