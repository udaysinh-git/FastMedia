//! The side of the worker: one request after the other.

use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use bytes::Bytes;
use fm_core::{
    ByteSource, Cancel, DecodeCtx, DecodeError, FrameReader, ImageReader, MemorySource, Version,
    VfsError, VfsErrorKind,
};

use crate::Film;
use crate::section::{Area, Section};
use crate::system::{self, Parent, Pipe};
use crate::wire::{
    Answer, Ask, FilmAsk, Given, Reply, Request, WireAnim, WireFile, WireInfo, Writer, receive,
    send, version,
};

/// Decoders of some formats go one level deeper for each level in the file.
const STACK: usize = 64 << 20;
/// Between two looks at whether somebody still waits for the job.
const TICK: Duration = Duration::from_millis(5);

/// The decoders, which belong to crates above this one.
pub trait Service: Send + Sync {
    /// Before the first job. `libmpv` is the path in the settings, or empty.
    fn prepare(&self, libmpv: &str);

    /// The name of the decoder, and the open file.
    fn open(
        &self,
        file: Arc<dyn ByteSource>,
        name: Option<&str>,
        ctx: &DecodeCtx,
    ) -> Result<(&'static str, Box<dyn ImageReader>), DecodeError>;

    fn film(
        &self,
        file: Arc<dyn ByteSource>,
        ask: &FilmAsk,
        cancel: &Cancel,
    ) -> Result<Film, DecodeError>;
}

/// Works for the process that has started this one, until that closes the pipe.
pub fn run(service: &'static dyn Service) -> ExitCode {
    let result = greet(service).and_then(|line| {
        let desk = Arc::new(Desk::default());
        let (section, clock) = (Arc::clone(&line.section), Arc::clone(&desk));
        let parent = Parent::find();
        thread::Builder::new()
            .name("clock".into())
            .spawn(move || clock.watch(&section, &parent))?;
        let work = move || work(service, &line, &desk);
        let worker = thread::Builder::new()
            .stack_size(if std::env::var_os("FM_STACK").is_some() {
                4 << 20
            } else {
                STACK
            })
            .spawn(work)?;
        worker.join().unwrap_or(Err(io::ErrorKind::Other.into()))
    });
    match result {
        Err(error) if error.kind() != io::ErrorKind::UnexpectedEof => {
            eprintln!("fm-worker: {error}");
            ExitCode::FAILURE
        }
        _ => ExitCode::SUCCESS,
    }
}

/// Takes the shared memory and gives up all other rights.
fn greet(service: &dyn Service) -> io::Result<Arc<Line>> {
    let mut pipe = system::inherited()?;
    let hello = receive::<Request>(&mut *pipe.read)?;
    let Ask::Hello {
        version: theirs,
        section,
        libmpv,
        is_thumb,
    } = hello.ask
    else {
        return Err(io::ErrorKind::InvalidData.into());
    };
    // Said before anything else of the message is used.
    if theirs != version() {
        let limits = "another version".into();
        let version = version();
        send(&mut *pipe.write, &Reply::Ready { version, limits })?;
        return Err(io::ErrorKind::InvalidData.into());
    }
    let section = Arc::new(system::open_section(section)?);
    if is_thumb {
        system::step_back();
    }
    if std::env::var_os("FM_HEAP").is_none() {
        system::keep_memory();
    }
    let limits = system::restrict(&libmpv);
    service.prepare(&libmpv);
    let version = version();
    send(&mut *pipe.write, &Reply::Ready { version, limits })?;
    Ok(Arc::new(Line {
        section,
        pipe: Mutex::new(pipe),
    }))
}

struct Line {
    section: Arc<Section>,
    pipe: Mutex<Pipe>,
}

impl Line {
    fn pipe(&self) -> MutexGuard<'_, Pipe> {
        self.pipe.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn receive(&self) -> io::Result<Request> {
        receive(&mut *self.pipe().read)
    }

    fn send(&self, reply: &Reply) -> io::Result<()> {
        send(&mut *self.pipe().write, reply)
    }
}

/// The call that is being worked on.
#[derive(Default)]
struct Desk {
    call: Mutex<Option<(u32, Cancel)>>,
    changed: Condvar,
}

impl Desk {
    fn put(&self, call: Option<(u32, Cancel)>) {
        *self.call.lock().unwrap_or_else(PoisonError::into_inner) = call;
        self.changed.notify_one();
    }

    /// Passes the wish of the host on to the decoder. Sleeps while there is no call.
    fn watch(&self, section: &Section, parent: &Parent) {
        let mut call = self.call.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            call = match &*call {
                None => { self.changed.wait(call) }.unwrap_or_else(PoisonError::into_inner),
                Some((number, cancel)) => {
                    if section.cancelled().load(Ordering::Relaxed) == *number {
                        cancel.cancel();
                    }
                    if parent.is_gone() {
                        std::process::exit(1);
                    }
                    let tick = if std::env::var_os("FM_CLOCK").is_some() {
                        TICK * 200
                    } else {
                        TICK
                    };
                    let waited = self.changed.wait_timeout(call, tick);
                    waited.unwrap_or_else(PoisonError::into_inner).0
                }
            };
        }
    }
}

/// The file that is open.
#[derive(Default)]
struct Session {
    reader: Option<Box<dyn ImageReader>>,
    frames: Option<Box<dyn FrameReader>>,
    /// Somebody waits for what is done with it.
    is_live: Arc<AtomicBool>,
    /// Spent on reads of the host.
    waited: Arc<Mutex<Duration>>,
}

impl Session {
    fn waited(&self) -> Duration {
        *self.waited.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn work(service: &dyn Service, line: &Arc<Line>, desk: &Desk) -> io::Result<()> {
    let mut session = Session::default();
    loop {
        let request = line.receive()?;
        let start = Instant::now();
        let limits = request.limits.limits();
        let cancel = Cancel::new();
        desk.put(Some((request.call, cancel.clone())));
        if matches!(request.ask, Ask::Open(_) | Ask::Film(..) | Ask::Close) {
            session = Session::default();
        }
        session.is_live.store(true, Ordering::Relaxed);
        let ctx = DecodeCtx::new(&cancel, &limits);
        let before = session.waited();
        let mut writer = Writer::new(&line.section);
        let job = Job { service, line };
        let answer = job.answer(request.ask, &mut session, &ctx, &mut writer);
        session.is_live.store(false, Ordering::Relaxed);
        desk.put(None);
        let answer = answer.map(Box::new).map_err(|error| writer.error(error));
        let waited = session.waited().saturating_sub(before);
        let busy = start.elapsed().saturating_sub(waited);
        let busy = u64::try_from(busy.as_micros()).unwrap_or(u64::MAX);
        line.send(&Reply::Done { busy, answer })?;
    }
}

struct Job<'a> {
    service: &'a dyn Service,
    line: &'a Arc<Line>,
}

impl Job<'_> {
    fn answer(
        self,
        ask: Ask,
        session: &mut Session,
        ctx: &DecodeCtx,
        writer: &mut Writer<'_>,
    ) -> Result<Answer, DecodeError> {
        let gone = || DecodeError::damaged("no file is open");
        let reader = session.reader.as_mut();
        Ok(match ask {
            Ask::Hello { .. } => return Err(gone()),
            Ask::Close => Answer::Nothing,
            Ask::Open(file) => {
                let name = file.name.clone();
                let file = self.file(&file, session)?;
                let (decoder, reader) = self.service.open(file, name.as_deref(), ctx)?;
                let info = WireInfo::new(reader.info());
                session.reader = Some(reader);
                Answer::Opened {
                    decoder: decoder.into(),
                    info,
                }
            }
            Ask::TurnTo(page) => {
                let reader = reader.ok_or_else(gone)?;
                reader.turn_to(page, ctx)?;
                Answer::Info(WireInfo::new(reader.info()))
            }
            Ask::Preview(least) => {
                let picture = reader.ok_or_else(gone)?.preview(least, ctx)?;
                let picture = picture.map(|picture| writer.picture(&picture));
                Answer::Picture(picture.transpose()?)
            }
            Ask::Decode { page, target } => {
                let request = target.request(page);
                let picture = reader.ok_or_else(gone)?.decode(&request, ctx)?;
                Answer::Picture(Some(writer.picture(&picture)?))
            }
            Ask::Frames => {
                let reader = session.reader.take().ok_or_else(gone)?;
                session.frames = reader.frames();
                let frames = session.frames.as_ref();
                Answer::Frames(frames.map(|frames| WireAnim::new(frames.info())))
            }
            Ask::NextFrame => {
                let frame = session.frames.as_mut().ok_or_else(gone)?.next(ctx)?;
                let frame = frame.map(|frame| writer.frame(&frame));
                Answer::Frame(frame.transpose()?)
            }
            Ask::Rewind => {
                session.frames.as_mut().ok_or_else(gone)?.rewind()?;
                Answer::Nothing
            }
            Ask::Film(file, ask) => {
                let file = self.file(&file, session)?;
                let film = self.service.film(file, &ask, ctx.cancel)?;
                Answer::Film(writer.film(&film)?)
            }
        })
    }

    fn file(&self, file: &WireFile, session: &Session) -> Result<Arc<HostFile>, DecodeError> {
        let version = file.version();
        let whole = match (file.is_whole, file.len) {
            (true, Some(len)) => {
                let bytes = usize::try_from(len).ok();
                let bytes = bytes.and_then(|len| self.line.section.input(len));
                let bytes = bytes.ok_or_else(|| DecodeError::damaged("the file is not there"))?;
                Some(MemorySource::new(bytes))
            }
            _ => None,
        };
        Ok(Arc::new(HostFile {
            line: Arc::clone(self.line),
            len: file.len,
            version,
            path: file.is_local.then(|| "file".into()),
            whole,
            is_live: Arc::clone(&session.is_live),
            waited: Arc::clone(&session.waited),
        }))
    }
}

/// A file that the host reads.
struct HostFile {
    line: Arc<Line>,
    len: Option<u64>,
    version: Version,
    /// Says only that there is one.
    path: Option<PathBuf>,
    whole: Option<MemorySource>,
    is_live: Arc<AtomicBool>,
    waited: Arc<Mutex<Duration>>,
}

impl HostFile {
    fn ask(&self, offset: u64, buf: &mut [u8]) -> Result<usize, VfsError> {
        let mut pipe = self.line.pipe();
        // A thread that a decoder has left behind must not speak between two calls.
        if !self.is_live.load(Ordering::Relaxed) {
            return Err(VfsErrorKind::Cancelled.into());
        }
        let len = u32::try_from(buf.len()).unwrap_or(u32::MAX);
        let start = Instant::now();
        let given = send(&mut *pipe.write, &Reply::Need { offset, len })
            .and_then(|()| receive::<Given>(&mut *pipe.read));
        *self.waited.lock().unwrap_or_else(PoisonError::into_inner) += start.elapsed();
        match given.map_err(VfsError::from)? {
            Given::Bytes(count) => {
                let count = count as usize;
                let part = buf.get_mut(..count);
                let read = part.and_then(|part| self.line.section.read(Area::Input, 0, part));
                read.map(|()| count)
                    .ok_or_else(|| VfsErrorKind::Protocol.into())
            }
            Given::Cancelled => Err(VfsErrorKind::Cancelled.into()),
            Given::Failed => Err(VfsErrorKind::Other.into()),
        }
    }
}

impl ByteSource for HostFile {
    fn len(&self) -> Option<u64> {
        self.len
    }

    fn version(&self) -> &Version {
        &self.version
    }

    fn read_at(&self, offset: u64, buf: &mut [u8], cancel: &Cancel) -> Result<usize, VfsError> {
        if let Some(whole) = &self.whole {
            return whole.read_at(offset, buf, cancel);
        }
        if cancel.is_cancelled() {
            return Err(VfsErrorKind::Cancelled.into());
        }
        if buf.is_empty() {
            return Ok(0);
        }
        self.ask(offset, buf)
    }

    fn whole(&self) -> Option<Bytes> {
        self.whole.as_ref().and_then(ByteSource::whole)
    }

    fn local_path(&self) -> Option<&Path> {
        self.path.as_deref()
    }
}
