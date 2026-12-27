//! Single instance channel between a new process and the running one.
//!
//! The first process owns the channel. Every later one hands over its files and ends, so it must
//! ask before it touches the GPU, a window or a decoder. The channel is a named pipe on Windows and
//! a Unix domain socket with a file lock elsewhere. The system frees both when the owner crashes.
#![allow(unsafe_code)]

mod collect;
mod message;
#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(unix, path = "unix.rs")]
mod system;
#[cfg(test)]
mod tests;

use std::io::{self, ErrorKind};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub use collect::{Collector, GAP, Opening};
pub use message::Request;

use system::{Address, Listener, Stream};

/// A running process that does not answer in this time is left alone.
const ANSWER: Duration = Duration::from_millis(200);
/// A caller sends everything at once, so a slower one is broken and must not keep the others
/// waiting past their own limit.
const SERVE: Duration = Duration::from_millis(100);
const RETRY: Duration = Duration::from_millis(1);
/// The owner gives up after this many failures of the system in a row.
const MAX_FAILURES: u32 = 10;

const TAKEN: u8 = 0x06;
const REFUSED: u8 = 0x15;

/// Names the channel. Copies with another data folder, user or desktop have another one.
#[derive(Clone, Debug)]
pub struct Channel(Address);

impl Channel {
    pub fn new(data_folder: &Path) -> io::Result<Self> {
        system::address(data_folder).map(Self)
    }
}

pub enum Claim {
    /// This process is the first one.
    Owner(Owner),
    /// The running process has taken the files. This one can end.
    HandedOver,
    /// The running process does not answer or does not want the files.
    Alone,
}

pub struct Owner {
    /// Closed when the server is dropped.
    pub arrivals: Receiver<Arrival>,
    pub server: Server,
}

/// A checked request of another process.
#[derive(Debug)]
pub struct Arrival {
    pub request: Request,
    pub at: Instant,
}

/// Becomes the owner of the channel or gives `request` to the owner. Returns after 200 ms at the
/// latest, apart from delays of the system.
pub fn claim(channel: &Channel, request: &Request) -> Claim {
    ask(&channel.0, request, Instant::now() + ANSWER).unwrap_or_else(|error| {
        tracing::warn!(%error, "the running process does not take the files");
        Claim::Alone
    })
}

fn ask(address: &Address, request: &Request, deadline: Instant) -> io::Result<Claim> {
    loop {
        if let Some(listener) = Listener::claim(address)? {
            return Server::start(address, listener).map(Claim::Owner);
        }
        match hand_over(address, request, deadline) {
            Ok(true) => return Ok(Claim::HandedOver),
            Ok(false) => return Ok(Claim::Alone),
            // The owner is just starting or just ending.
            Err(error) if is_gone(&error) && Instant::now() < deadline => thread::sleep(RETRY),
            Err(error) => return Err(error),
        }
    }
}

fn is_gone(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::NotFound
            | ErrorKind::ConnectionRefused
            | ErrorKind::ConnectionReset
            | ErrorKind::ConnectionAborted
            | ErrorKind::BrokenPipe
            | ErrorKind::UnexpectedEof
    )
}

/// Returns whether the owner has taken the request.
fn hand_over(address: &Address, request: &Request, deadline: Instant) -> io::Result<bool> {
    let bytes = message::encode(request)?;
    let stream = Stream::connect(address, deadline)?;
    write_all(&stream, &bytes, deadline)?;
    let mut answer = [0];
    read_exact(&stream, &mut answer, deadline)?;
    Ok(answer == [TAKEN])
}

/// Answers other processes on a thread of its own until it is dropped.
pub struct Server {
    address: Address,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    fn start(address: &Address, listener: Listener) -> io::Result<Owner> {
        let (sender, arrivals) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let stop = stop.clone();
            let builder = thread::Builder::new().name("instance".into());
            builder.spawn(move || serve(listener, &sender, &stop))?
        };
        Ok(Owner {
            arrivals,
            server: Self {
                address: address.clone(),
                stop,
                thread: Some(thread),
            },
        })
    }
}

impl Drop for Server {
    /// Afterwards the next process becomes the owner.
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // The thread sleeps until somebody connects. While it serves a caller this can fail, but
        // then the thread looks at `stop` next.
        let _ = system::poke(&self.address);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn serve(mut listener: Listener, arrivals: &Sender<Arrival>, stop: &AtomicBool) {
    let mut failures = 0;
    while !stop.load(Ordering::Acquire) {
        match listener.accept() {
            Ok(stream) => {
                failures = 0;
                if let Err(error) = receive(&stream, arrivals) {
                    tracing::debug!(%error, "a caller was not served");
                }
            }
            Err(error) => {
                tracing::warn!(%error, "cannot listen for other processes");
                failures += 1;
                if failures == MAX_FAILURES {
                    return;
                }
                thread::sleep(SERVE);
            }
        }
    }
}

fn receive(stream: &Stream, arrivals: &Sender<Arrival>) -> io::Result<()> {
    let at = Instant::now();
    let deadline = at + SERVE;
    let request = read_request(stream, deadline);
    if let Err(error) = &request
        && error.kind() != ErrorKind::InvalidData
    {
        return request.map(|_| ());
    }
    let answer = if request.is_ok() { TAKEN } else { REFUSED };
    // A caller that has given up opens its files itself.
    write_all(stream, &[answer], deadline)?;
    if let Ok(request) = &request {
        let _ = arrivals.send(Arrival {
            request: request.clone(),
            at,
        });
    }
    // The answer could be lost if this side closed first.
    let _ = stream.read(&mut [0], deadline);
    request.map(|_| ())
}

fn read_request(stream: &Stream, deadline: Instant) -> io::Result<Request> {
    let mut length = [0; message::HEADER];
    read_exact(stream, &mut length, deadline)?;
    let mut body = vec![0; message::length(length)?];
    read_exact(stream, &mut body, deadline)?;
    message::decode(&body)
}

fn read_exact(stream: &Stream, mut into: &mut [u8], deadline: Instant) -> io::Result<()> {
    while !into.is_empty() {
        match stream.read(into, deadline)? {
            0 => return Err(ErrorKind::UnexpectedEof.into()),
            count => into = &mut into[count..],
        }
    }
    Ok(())
}

fn write_all(stream: &Stream, mut bytes: &[u8], deadline: Instant) -> io::Result<()> {
    while !bytes.is_empty() {
        match stream.write(bytes, deadline)? {
            0 => return Err(ErrorKind::BrokenPipe.into()),
            count => bytes = &bytes[count..],
        }
    }
    Ok(())
}

/// Time until `deadline`, or an error when it has passed.
fn remaining(deadline: Instant) -> io::Result<Duration> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err(ErrorKind::TimedOut.into());
    }
    Ok(left)
}

/// A short name for everything that keeps channels apart.
fn key(parts: &[&[u8]]) -> String {
    let mut hasher = blake3::Hasher::new();
    for part in parts {
        hasher.update(&(part.len() as u64).to_le_bytes());
        hasher.update(part);
    }
    // A Unix socket allows about 100 bytes for the whole path.
    hasher.finalize().to_hex()[..16].to_owned()
}
