//! Reads an archive for our code and for the unpackers, which know no cancel and no deadline.

use std::io::{self, Read, Seek, SeekFrom, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use fm_core::{ByteSource, Cancel, DecodeCtx, DecodeError, FormatId};

use crate::input;
use crate::rows::cut_off;

/// Waiting for a server does not count against the deadline up to this.
const MAX_WAIT: Duration = Duration::from_secs(60);

#[derive(Clone)]
pub struct File {
    shared: Arc<Shared>,
    at: u64,
}

struct Shared {
    src: Arc<dyn ByteSource>,
    cancel: Cancel,
    deadline: Instant,
    /// Nanoseconds spent in the source.
    waited: AtomicU64,
    /// What has stopped an unpacker, which may report it as something else.
    failure: Mutex<Option<DecodeError>>,
}

impl File {
    pub fn new(src: &Arc<dyn ByteSource>, ctx: &DecodeCtx) -> Self {
        Self {
            shared: Arc::new(Shared {
                src: Arc::clone(src),
                cancel: ctx.cancel.clone(),
                deadline: ctx.limits.deadline,
                waited: AtomicU64::new(0),
                failure: Mutex::default(),
            }),
            at: 0,
        }
    }

    pub fn len(&self) -> Result<u64, DecodeError> {
        let len = self.shared.src.len();
        len.ok_or_else(|| DecodeError::unsupported(FormatId::Unknown, "the size is not known"))
    }

    pub fn waited(&self) -> Duration {
        let waited = self.shared.waited.load(Ordering::Relaxed);
        Duration::from_nanos(waited).min(MAX_WAIT)
    }

    pub fn check(&self) -> Result<(), DecodeError> {
        if self.shared.cancel.is_cancelled() {
            Err(DecodeError::Cancelled)
        } else if Instant::now() >= self.shared.deadline + self.waited() {
            Err(DecodeError::TimedOut)
        } else {
            Ok(())
        }
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<usize, DecodeError> {
        self.check()?;
        let shared = &*self.shared;
        let start = Instant::now();
        let count = shared.src.read_at(offset, buf, &shared.cancel);
        let took = u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX);
        shared.waited.fetch_add(took, Ordering::Relaxed);
        Ok(count?)
    }

    /// Exactly `len` bytes.
    pub fn part(&self, offset: u64, len: u64) -> Result<Vec<u8>, DecodeError> {
        // Asked first, so that a wrong number in the file takes no memory.
        let end = offset.checked_add(len).ok_or_else(cut_off)?;
        if end > self.len()? {
            return Err(cut_off());
        }
        input::probe(len)?;
        let mut part = vec![0; usize::try_from(len).map_err(|_| cut_off())?];
        let mut filled = 0;
        while filled < part.len() {
            match self.read_at(offset + filled as u64, &mut part[filled..])? {
                0 => return Err(cut_off()),
                count => filled += count,
            }
        }
        Ok(part)
    }

    /// Keeps the first error for `reason` and gives one that the unpacker understands.
    fn stop(&self, error: DecodeError) -> io::Error {
        let failure = &self.shared.failure;
        let mut failure = failure.lock().unwrap_or_else(PoisonError::into_inner);
        failure.get_or_insert(error);
        io::Error::other("stopped")
    }

    /// Why an unpacker has ended: the error from below, or its own.
    pub fn reason(&self, own: DecodeError) -> DecodeError {
        let failure = &self.shared.failure;
        let mut failure = failure.lock().unwrap_or_else(PoisonError::into_inner);
        failure.take().unwrap_or(own)
    }
}

impl Read for File {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let count = self.read_at(self.at, buf).map_err(|e| self.stop(e))?;
        self.at += count as u64;
        Ok(count)
    }
}

impl Seek for File {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let place = match to {
            SeekFrom::Start(offset) => Some(offset),
            SeekFrom::Current(offset) => self.at.checked_add_signed(offset),
            SeekFrom::End(offset) => {
                let len = self.len().map_err(|e| self.stop(e))?;
                len.checked_add_signed(offset)
            }
        };
        self.at = place.ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.at)
    }
}

/// Takes what an unpacker writes, and stops it at the limit, the deadline and a cancel.
pub struct Gather<'a> {
    file: &'a File,
    left: &'a mut u64,
    most: u64,
    keep: bool,
    pub bytes: Vec<u8>,
}

impl<'a> Gather<'a> {
    /// `left` is what may still be unpacked of `most`. Without `keep` the bytes are only counted.
    pub fn new(file: &'a File, left: &'a mut u64, most: u64, keep: bool) -> Self {
        Self {
            file,
            left,
            most,
            keep,
            bytes: Vec::new(),
        }
    }
}

impl Write for Gather<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.file.check().map_err(|e| self.file.stop(e))?;
        let Some(left) = self.left.checked_sub(buf.len() as u64) else {
            return Err(self.file.stop(DecodeError::TooLarge {
                needed: self.most.saturating_add(1),
                allowed: self.most,
            }));
        };
        *self.left = left;
        if self.keep {
            if self.bytes.try_reserve(buf.len()).is_err() {
                let bytes = buf.len() as u64;
                let error = fm_core::AllocError { bytes };
                return Err(self.file.stop(error.into()));
            }
            self.bytes.extend_from_slice(buf);
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
