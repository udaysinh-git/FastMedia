//! Gaussian splats. [`stream`] reads a file in parts and hands each one to a [`Sink`], so that the
//! first of them are on screen long before a large file is read. Nothing of a file stays here.

mod cameras;
mod extent;
mod pack;
mod ply;
mod raw;
mod spz;
#[cfg(test)]
mod tests;

use std::io::{BufRead, BufReader, Read};

use fm_core::{Cancel, DecodeError, FormatId, sniff};

pub use cameras::Cameras;
pub use extent::{Extent, depth_of_pick};
pub use pack::{BASE_WORDS, Splat, unpack_harmonic};

use crate::check;

/// Splats in a part. A multiple of the splats in a row of a texture.
pub const PART: usize = 1 << 15;
/// The most bands of harmonics that are read.
pub const MOST_DEGREE: u8 = 3;
/// Bytes at the start of a file that tell what it is.
pub const HEAD: usize = 16 << 10;

/// What a file says about itself before its splats.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Head {
    pub format: FormatId,
    pub count: usize,
    /// Bands of harmonics above the plain colour, up to [`MOST_DEGREE`].
    pub degree: u8,
    /// Trained with filtering: a splat smaller than a pixel gets weaker, not only larger.
    pub antialiased: bool,
    /// -Y is up, as in everything that comes from training.
    pub is_y_down: bool,
}

/// Some of the splats, packed for the GPU.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Part {
    /// The number of its first splat, a multiple of [`PART`].
    pub first: usize,
    /// See [`Splat::pack`]. Empty when only harmonics follow.
    pub base: Vec<[u32; BASE_WORDS]>,
    /// Four words for each band of each splat. Empty when they come later or never.
    pub harmonics: Vec<u32>,
}

/// Takes what [`stream`] reads.
pub trait Sink {
    /// Called once, before all parts. Returns how many of the bands are wanted.
    fn begin(&mut self, head: &Head) -> Result<u8, DecodeError>;
    fn add(&mut self, part: Part) -> Result<(), DecodeError>;
}

/// Whether [`stream`] reads this file. `head` is its first [`HEAD`] bytes. A cloud that has the
/// colours of splats without their shapes is left to the other loaders.
pub fn is_splat(head: &[u8], name: &str) -> bool {
    match format(head, name) {
        FormatId::PlySplat => {
            let has = |word: &[u8]| head.windows(word.len()).any(|found| found == word);
            has(b"packed_position") || has(b"scale_0") && has(b"rot_0")
        }
        FormatId::SplatRaw | FormatId::Spz => true,
        _ => false,
    }
}

fn format(head: &[u8], name: &str) -> FormatId {
    if head.starts_with(spz::MAGIC) {
        return FormatId::Spz;
    }
    sniff(&head[..head.len().min(fm_core::SNIFF_LEN)], Some(name)).format
}

/// Reads all splats. `length` is that of the whole file. Returns false when the file ends too
/// early, after everything before that was handed over.
pub fn stream(
    name: &str,
    source: &mut dyn Read,
    length: Option<u64>,
    sink: &mut dyn Sink,
    cancel: &Cancel,
) -> Result<bool, DecodeError> {
    let mut source = BufReader::with_capacity(1 << 20, source);
    let format = format(source.fill_buf()?, name);
    match format {
        FormatId::PlySplat => ply::stream(&mut source, length, sink, cancel),
        FormatId::SplatRaw => raw::stream(&mut source, length, sink, cancel),
        FormatId::Spz => spz::stream(&mut source, sink, cancel),
        other => Err(DecodeError::unsupported(other, "this is no file of splats")),
    }
}

/// Fills as much of the buffer as there is.
fn fill(source: &mut dyn Read, buffer: &mut [u8]) -> Result<usize, DecodeError> {
    let mut there = 0;
    while there < buffer.len() {
        match source.read(&mut buffer[there..]) {
            Ok(0) => break,
            Ok(count) => there += count,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(there)
}

/// Reads `count` records of `size` bytes and passes the whole ones of each [`PART`] to `each`, with
/// the number of the first one. Returns false when they end too early.
fn records(
    source: &mut dyn Read,
    count: usize,
    size: usize,
    cancel: &Cancel,
    mut each: impl FnMut(usize, &[u8]) -> Result<(), DecodeError>,
) -> Result<bool, DecodeError> {
    let mut buffer = vec![0; PART.min(count) * size];
    let mut first = 0;
    while first < count {
        check(cancel)?;
        let wanted = (count - first).min(PART) * size;
        let there = fill(source, &mut buffer[..wanted])?;
        let whole = there - there % size;
        if whole > 0 {
            each(first, &buffer[..whole])?;
        }
        if there < wanted {
            return Ok(false);
        }
        first += PART;
    }
    Ok(true)
}

fn count_of(count: u64) -> Result<usize, DecodeError> {
    match u32::try_from(count) {
        Ok(0) => Err(DecodeError::damaged("the file holds no splats")),
        Ok(count) => Ok(count as usize),
        Err(_) => Err(DecodeError::damaged("the file has a wrong count")),
    }
}
