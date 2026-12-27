use std::sync::atomic::{AtomicU64, Ordering};

use bytes::Bytes;
use fm_core::{ByteSource, Cancel, MemorySource, Version, VfsError, VfsErrorKind};

/// A file that is read piece by piece, like one on a server, and misbehaves at a chosen offset.
#[derive(Debug, Default)]
pub struct ScriptedSource {
    inner: MemorySource,
    size_unknown: bool,
    max_read: Option<usize>,
    cancel_at: Option<u64>,
    fail_at: Option<(u64, VfsErrorKind)>,
    bytes_read: AtomicU64,
}

impl ScriptedSource {
    pub fn new(bytes: impl Into<Bytes>) -> Self {
        Self {
            inner: MemorySource::new(bytes),
            ..Self::default()
        }
    }

    /// The server does not tell the size.
    pub fn size_unknown(mut self) -> Self {
        self.size_unknown = true;
        self
    }

    /// Return at most `bytes` per read.
    pub fn short_reads(mut self, bytes: usize) -> Self {
        self.max_read = Some(bytes);
        self
    }

    /// The first read that passes `offset` succeeds and then cancels the token it was given.
    pub fn cancel_at(mut self, offset: u64) -> Self {
        self.cancel_at = Some(offset);
        self
    }

    /// Reads that pass `offset` fail.
    pub fn fail_at(mut self, offset: u64, kind: VfsErrorKind) -> Self {
        self.fail_at = Some((offset, kind));
        self
    }

    /// Bytes handed out so far, repeated reads included.
    pub fn bytes_read(&self) -> u64 {
        self.bytes_read.load(Ordering::Relaxed)
    }
}

impl ByteSource for ScriptedSource {
    fn len(&self) -> Option<u64> {
        if self.size_unknown {
            None
        } else {
            self.inner.len()
        }
    }

    fn version(&self) -> &Version {
        self.inner.version()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8], cancel: &Cancel) -> Result<usize, VfsError> {
        let len = buf.len().min(self.max_read.unwrap_or(usize::MAX));
        let count = self.inner.read_at(offset, &mut buf[..len], cancel)?;
        let end = offset + count as u64;
        if let Some((at, kind)) = &self.fail_at
            && end > *at
        {
            return Err(kind.clone().into());
        }
        if self.cancel_at.is_some_and(|at| end > at) {
            cancel.cancel();
        }
        self.bytes_read.fetch_add(count as u64, Ordering::Relaxed);
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_the_script() {
        let source = ScriptedSource::new(vec![7; 100])
            .short_reads(30)
            .size_unknown()
            .cancel_at(50)
            .fail_at(80, VfsErrorKind::ConnectionLost);
        let mut buf = [0; 64];
        let cancel = Cancel::new();
        assert_eq!(source.len(), None);
        assert_eq!(source.read_at(0, &mut buf, &cancel).unwrap(), 30);
        assert!(!cancel.is_cancelled());
        assert_eq!(source.read_at(30, &mut buf, &cancel).unwrap(), 30);
        assert!(cancel.is_cancelled());
        assert_eq!(source.bytes_read(), 60);
        let error = source.read_at(60, &mut buf, &Cancel::new()).unwrap_err();
        assert_eq!(error.kind, VfsErrorKind::ConnectionLost);
    }
}
