use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use bytes::Bytes;
use fm_core::{ByteSource, Cancel, VPath, Version, VfsError, VfsErrorKind};

use super::{Remote, lock, retrying};

const BLOCK: u64 = 64 << 10;
/// Blocks in memory for each open file.
const KEEP: usize = 512;
/// A request of a reader that goes through a file does not grow when the last one took longer than
/// this. It has to end before the next place in the file can be read.
const SLOW: Duration = Duration::from_millis(600);
/// Between two looks at the cancel token while another thread fetches.
const LOOK: Duration = Duration::from_millis(50);

/// A file on a server that is read in blocks. Reading on from where the last request ended makes
/// the next one larger, so a reader that goes through the file finds most blocks already there.
pub struct BlockFile {
    remote: Arc<dyn Remote>,
    path: VPath,
    version: Version,
    len: u64,
    state: Mutex<State>,
    arrived: Condvar,
    /// Bytes that [`BlockFile::read_all`] has got so far.
    done: AtomicU64,
}

#[derive(Default)]
struct State {
    blocks: HashMap<u64, Block>,
    /// Rises with each use of a block.
    clock: u64,
    fetching: bool,
    /// The block after the last request.
    next: u64,
    /// Blocks of the last request.
    grown: u64,
    /// How long it took.
    took: Duration,
}

struct Block {
    bytes: Bytes,
    used: u64,
}

/// Lets the others go on, also after a panic of the protocol.
struct Fetching<'a>(&'a BlockFile);

impl Drop for Fetching<'_> {
    fn drop(&mut self) {
        lock(&self.0.state).fetching = false;
        self.0.arrived.notify_all();
    }
}

impl BlockFile {
    pub(super) fn new(remote: Arc<dyn Remote>, path: VPath, version: Version, len: u64) -> Self {
        Self {
            remote,
            path,
            version,
            len,
            state: Mutex::default(),
            arrived: Condvar::new(),
            done: AtomicU64::new(0),
        }
    }

    /// Does not fill the block cache.
    pub(super) fn read_all(&self, cancel: &Cancel) -> Result<Bytes, VfsError> {
        let max = u64::from(self.remote.tuning().max_range);
        let mut whole = Vec::new();
        whole
            .try_reserve_exact(self.len as usize)
            .map_err(|_| VfsError::from(VfsErrorKind::TooLarge))?;
        while (whole.len() as u64) < self.len {
            let offset = whole.len() as u64;
            whole.extend_from_slice(&self.fetch(offset, max.min(self.len - offset), cancel)?);
            self.done.store(whole.len() as u64, Ordering::Relaxed);
        }
        Ok(whole.into())
    }

    /// Bytes that are there, and all bytes of the file.
    pub(super) fn progress(&self, path: &VPath) -> Option<(u64, u64)> {
        (self.path == *path).then(|| (self.done.load(Ordering::Relaxed), self.len))
    }

    fn fetch(&self, offset: u64, len: u64, cancel: &Cancel) -> Result<Bytes, VfsError> {
        let bytes = retrying(cancel, || {
            self.remote
                .read(&self.path, &self.version, offset, len as u32, cancel)
        })?;
        if bytes.len() as u64 == len {
            Ok(bytes)
        } else {
            Err(VfsError {
                place: self.remote.place(),
                path: Some(self.path.clone()),
                ..VfsErrorKind::Changed.into()
            })
        }
    }

    /// The next request for a reader that wants `wanted` blocks from `first` on.
    fn plan(&self, state: &mut State, first: u64, wanted: u64) -> u64 {
        let tuning = self.remote.tuning();
        let max = (u64::from(tuning.max_range) / BLOCK).max(1);
        let near = tuning.reopen_cost / BLOCK;
        let goes_on = first >= state.next && first - state.next <= near;
        state.grown = match state.grown {
            0 => 1,
            _ if !goes_on => 1,
            1 => 8,
            grown if state.took > 2 * SLOW => (grown / 2).max(4),
            grown if state.took > SLOW => grown,
            grown => (grown * 2).min(max),
        };
        let end = (first + state.grown.max(wanted).min(max)).min(self.len.div_ceil(BLOCK));
        let end = (first + 1..end)
            .find(|block| state.blocks.contains_key(block))
            .unwrap_or(end);
        state.next = end;
        end
    }
}

impl State {
    fn copy(&mut self, offset: u64, buf: &mut [u8]) -> usize {
        self.clock += 1;
        let mut done = 0;
        while done < buf.len() {
            let at = offset + done as u64;
            let Some(block) = self.blocks.get_mut(&(at / BLOCK)) else {
                break;
            };
            block.used = self.clock;
            let rest = block.bytes.get((at % BLOCK) as usize..).unwrap_or_default();
            if rest.is_empty() {
                break;
            }
            let count = rest.len().min(buf.len() - done);
            buf[done..done + count].copy_from_slice(&rest[..count]);
            done += count;
        }
        done
    }

    fn insert(&mut self, first: u64, bytes: &[u8]) {
        self.clock += 1;
        for (block, part) in (first..).zip(bytes.chunks(BLOCK as usize)) {
            // A copy, since a slice would keep the whole answer in memory.
            let bytes = Bytes::copy_from_slice(part);
            let used = self.clock;
            self.blocks.insert(block, Block { bytes, used });
        }
        if self.blocks.len() > KEEP {
            let mut used: Vec<u64> = self.blocks.values().map(|block| block.used).collect();
            used.sort_unstable();
            // The new blocks are the youngest, and a request is much smaller than the rest.
            let oldest = used[self.blocks.len() - KEEP * 3 / 4];
            self.blocks.retain(|_, block| block.used >= oldest);
        }
    }
}

impl ByteSource for BlockFile {
    fn len(&self) -> Option<u64> {
        Some(self.len)
    }

    fn version(&self) -> &Version {
        &self.version
    }

    fn read_at(&self, offset: u64, buf: &mut [u8], cancel: &Cancel) -> Result<usize, VfsError> {
        if offset >= self.len || buf.is_empty() {
            return Ok(0);
        }
        let first = offset / BLOCK;
        let wanted = (offset % BLOCK + buf.len() as u64).div_ceil(BLOCK);
        let mut state = lock(&self.state);
        loop {
            if cancel.is_cancelled() {
                return Err(VfsErrorKind::Cancelled.into());
            }
            let count = state.copy(offset, buf);
            if count > 0 {
                return Ok(count);
            }
            if state.fetching {
                let result = self.arrived.wait_timeout(state, LOOK);
                state = result.unwrap_or_else(PoisonError::into_inner).0;
                continue;
            }
            state.fetching = true;
            let end = self.plan(&mut state, first, wanted);
            drop(state);
            let fetching = Fetching(self);
            let start = first * BLOCK;
            let begun = Instant::now();
            let bytes = self.fetch(start, (end * BLOCK).min(self.len) - start, cancel)?;
            state = lock(&self.state);
            state.took = begun.elapsed();
            state.insert(first, &bytes);
            let count = state.copy(offset, buf);
            drop(state);
            drop(fetching);
            return Ok(count);
        }
    }
}
