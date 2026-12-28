//! Reading one file of an archive.

use std::sync::{Arc, Mutex, PoisonError};

use flate2::{Crc, Decompress, FlushDecompress, Status};
use fm_core::{ByteSource, Cancel, Version, VfsError, VfsErrorKind};

use super::{damaged, read};

/// Of the packed bytes, at once.
const INPUT: usize = 128 << 10;
/// Unpacked and thrown away to reach a place further on.
const SKIP: usize = 256 << 10;

/// A piece of the archive that is the file itself.
pub(super) struct Part {
    pub file: Arc<dyn ByteSource>,
    pub offset: u64,
    pub len: u64,
    pub version: Version,
}

impl ByteSource for Part {
    fn len(&self) -> Option<u64> {
        Some(self.len)
    }

    fn version(&self) -> &Version {
        &self.version
    }

    fn read_at(&self, offset: u64, buf: &mut [u8], cancel: &Cancel) -> Result<usize, VfsError> {
        let left = self.len.saturating_sub(offset).min(buf.len() as u64) as usize;
        if left == 0 {
            return Ok(0);
        }
        self.file
            .read_at(self.offset + offset, &mut buf[..left], cancel)
    }
}

/// Goes from the start to the end. A step back begins again, which is slow for a long film, but
/// films are seldom packed.
struct Flow {
    inflate: Decompress,
    input: Vec<u8>,
    /// What of `input` is not used yet.
    used: usize,
    /// The next packed byte to be read.
    packed_at: u64,
    at: u64,
    crc: Crc,
}

impl Flow {
    fn new() -> Self {
        Self {
            inflate: Decompress::new(false),
            input: Vec::new(),
            used: 0,
            packed_at: 0,
            at: 0,
            crc: Crc::new(),
        }
    }
}

pub(super) struct Unpacked {
    part: Part,
    size: u64,
    crc: Option<u32>,
    flow: Mutex<Flow>,
}

impl Unpacked {
    pub fn new(part: Part, size: u64, crc: Option<u32>) -> Self {
        Self {
            part,
            size,
            crc,
            flow: Mutex::new(Flow::new()),
        }
    }

    /// Fills `to` from where the flow is.
    fn go_on(&self, flow: &mut Flow, to: &mut [u8], cancel: &Cancel) -> Result<(), VfsError> {
        let mut filled = 0;
        while filled < to.len() {
            if flow.used == flow.input.len() {
                let left = (self.part.len - flow.packed_at).min(INPUT as u64) as usize;
                flow.input.resize(left, 0);
                flow.used = 0;
                read(&self.part, flow.packed_at, &mut flow.input, cancel)?;
                flow.packed_at += left as u64;
            }
            let (inputs, outputs) = (flow.inflate.total_in(), flow.inflate.total_out());
            let status = flow.inflate.decompress(
                &flow.input[flow.used..],
                &mut to[filled..],
                FlushDecompress::None,
            );
            let status = status.map_err(|_| damaged())?;
            let taken = (flow.inflate.total_in() - inputs) as usize;
            let given = (flow.inflate.total_out() - outputs) as usize;
            flow.used += taken;
            flow.crc.update(&to[filled..filled + given]);
            filled += given;
            flow.at += given as u64;
            let is_stuck = taken == 0 && given == 0;
            if (status == Status::StreamEnd || is_stuck) && filled < to.len() {
                return Err(damaged());
            }
        }
        if flow.at == self.size && self.crc.is_some_and(|crc| crc != flow.crc.sum()) {
            return Err(damaged());
        }
        Ok(())
    }
}

impl ByteSource for Unpacked {
    fn len(&self) -> Option<u64> {
        Some(self.size)
    }

    fn version(&self) -> &Version {
        &self.part.version
    }

    fn read_at(&self, offset: u64, buf: &mut [u8], cancel: &Cancel) -> Result<usize, VfsError> {
        let left = self.size.saturating_sub(offset).min(buf.len() as u64) as usize;
        if left == 0 {
            return Ok(0);
        }
        let mut flow = self.flow.lock().unwrap_or_else(PoisonError::into_inner);
        if offset < flow.at {
            *flow = Flow::new();
        }
        let mut skipped = Vec::new();
        while flow.at < offset {
            if cancel.is_cancelled() {
                return Err(VfsErrorKind::Cancelled.into());
            }
            skipped.resize((offset - flow.at).min(SKIP as u64) as usize, 0);
            if let Err(error) = self.go_on(&mut flow, &mut skipped, cancel) {
                *flow = Flow::new();
                return Err(error);
            }
        }
        if let Err(error) = self.go_on(&mut flow, &mut buf[..left], cancel) {
            *flow = Flow::new();
            return Err(error);
        }
        Ok(left)
    }
}
