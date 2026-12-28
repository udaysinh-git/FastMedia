//! `.spz` of Niantic, versions 2 to 4. A file has all positions, then all opacities, colours, scales
//! and rotations, and the harmonics last. All but those have to be there before the first splat can
//! be drawn.

use std::io::{BufRead, Read};

use flate2::bufread::GzDecoder;
use fm_core::{Cancel, DecodeError, FormatId};
use ruzstd::decoding::StreamingDecoder;

use super::pack::{add_harmonics, coefficients, color};
use super::{Head, PART, Part, Sink, Splat, count_of, fill, records};
use crate::check;

pub const MAGIC: &[u8] = b"NGSP";
/// Bytes of a splat in the parts before the harmonics.
const OPACITY: usize = 1;
const COLOR: usize = 3;
const SCALE: usize = 3;
const POSITION: usize = 9;
const ANTIALIASED: u8 = 1;

pub fn stream(
    source: &mut dyn BufRead,
    sink: &mut dyn Sink,
    cancel: &Cancel,
) -> Result<bool, DecodeError> {
    if source.fill_buf()?.starts_with(MAGIC) {
        return packed_apart(source, sink, cancel);
    }
    let mut source = GzDecoder::new(source);
    let mut bytes = [0; 16];
    source.read_exact(&mut bytes)?;
    let about = About::new(&bytes)?;
    if !(2..=3).contains(&about.version) {
        return Err(about.unknown());
    }
    let degree = sink.begin(&about.head)?;
    let sizes = about.sizes();
    let mut arrays: [Vec<u8>; 5] = Default::default();
    for (array, size) in arrays.iter_mut().zip(sizes) {
        *array = array_of(&mut source, size * about.head.count, cancel)?;
    }
    about.base(&arrays, sink, cancel)?;
    about.harmonics(&mut source, degree, sink, cancel)
}

/// Version 4: a header and a list of streams of Zstandard.
fn packed_apart(
    source: &mut dyn BufRead,
    sink: &mut dyn Sink,
    cancel: &Cancel,
) -> Result<bool, DecodeError> {
    let mut bytes = [0; 32];
    source.read_exact(&mut bytes)?;
    let about = About::new(&bytes)?;
    if about.version != 4 {
        return Err(about.unknown());
    }
    let damaged = || DecodeError::damaged("the list of streams makes no sense");
    let streams = usize::from(bytes[15]);
    let list = u64::from(word(&bytes, 16));
    let between = list.checked_sub(32).ok_or_else(damaged)?;
    if streams < 5 {
        return Err(damaged());
    }
    // Extensions, which change nothing about the splats.
    std::io::copy(&mut source.take(between), &mut std::io::sink())?;
    let mut lengths = Vec::with_capacity(streams);
    for _ in 0..streams {
        let mut entry = [0; 16];
        source.read_exact(&mut entry)?;
        let (packed, _) = entry.split_first_chunk::<8>().ok_or_else(damaged)?;
        lengths.push(u64::from_le_bytes(*packed));
    }
    let degree = sink.begin(&about.head)?;
    let mut arrays: [Vec<u8>; 5] = Default::default();
    for ((array, size), length) in arrays.iter_mut().zip(about.sizes()).zip(&lengths) {
        let mut stream = source.take(*length);
        *array = array_of(&mut unpacked(&mut stream)?, size * about.head.count, cancel)?;
        // The checksum, which the decoder may have left.
        std::io::copy(&mut stream, &mut std::io::sink())?;
    }
    about.base(&arrays, sink, cancel)?;
    match lengths.get(5) {
        Some(length) if about.degree > 0 && degree > 0 => {
            let mut stream = unpacked(source.take(*length))?;
            about.harmonics(&mut stream, degree, sink, cancel)
        }
        _ => Ok(about.degree == 0 || degree == 0),
    }
}

fn unpacked<R: Read>(stream: R) -> Result<impl Read, DecodeError> {
    StreamingDecoder::new(stream).map_err(|error| DecodeError::damaged(error.to_string()))
}

fn word(bytes: &[u8], at: usize) -> u32 {
    bytes[at..at + 4]
        .iter()
        .rev()
        .fold(0, |word, byte| word << 8 | u32::from(*byte))
}

/// Grows with what arrives, since the count in the header may be wrong.
fn array_of(source: &mut dyn Read, length: usize, cancel: &Cancel) -> Result<Vec<u8>, DecodeError> {
    const PIECE: usize = 4 << 20;
    let mut bytes = Vec::new();
    while bytes.len() < length {
        check(cancel)?;
        let there = bytes.len();
        bytes.resize((there + PIECE).min(length), 0);
        if fill(source, &mut bytes[there..])? < bytes.len() - there {
            return Err(DecodeError::damaged("the file ends too early"));
        }
    }
    Ok(bytes)
}

struct About {
    version: u32,
    head: Head,
    /// In the file, up to 4.
    degree: u8,
    fraction: u8,
}

impl About {
    fn new(bytes: &[u8]) -> Result<Self, DecodeError> {
        if !bytes.starts_with(MAGIC) {
            return Err(DecodeError::damaged("the header of the SPZ file is wrong"));
        }
        let (degree, fraction, flags) = (bytes[12], bytes[13], bytes[14]);
        if degree > 4 || fraction > 24 {
            return Err(DecodeError::damaged("the header of the SPZ file is wrong"));
        }
        Ok(Self {
            version: word(bytes, 4),
            head: Head {
                format: FormatId::Spz,
                count: count_of(word(bytes, 8).into())?,
                degree: degree.min(super::MOST_DEGREE),
                antialiased: flags & ANTIALIASED != 0,
                is_y_down: false,
            },
            degree,
            fraction,
        })
    }

    fn unknown(&self) -> DecodeError {
        let detail = format!("version {} of SPZ is not known", self.version);
        DecodeError::unsupported(FormatId::Spz, detail)
    }

    /// Bytes for each splat, in the order of the file.
    fn sizes(&self) -> [usize; 5] {
        [POSITION, OPACITY, COLOR, SCALE, self.rotation()]
    }

    fn rotation(&self) -> usize {
        if self.version == 2 { 3 } else { 4 }
    }

    fn base(
        &self,
        [positions, opacities, colors, scales, rotations]: &[Vec<u8>; 5],
        sink: &mut dyn Sink,
        cancel: &Cancel,
    ) -> Result<(), DecodeError> {
        let unit = 1.0 / f32::from(2_u16).powi(self.fraction.into());
        let size = self.rotation();
        let splat = |at: usize| {
            let three = |array: &[u8]| [0, 1, 2].map(|side| f32::from(array[at * 3 + side]));
            let position = [0, 1, 2].map(|side| {
                let from = at * POSITION + side * 3;
                let [low, middle, high] = [0, 1, 2].map(|byte| positions[from + byte]);
                // The sign is in the upper bit of the third byte.
                (i32::from_le_bytes([0, low, middle, high]) >> 8) as f32 * unit
            });
            let rotation = &rotations[at * size..(at + 1) * size];
            Splat {
                position,
                opacity: f32::from(opacities[at]) / 255.0,
                scale: three(scales).map(|scale| scale / 16.0 - 10.0),
                rotation: match size {
                    3 => first_three(rotation),
                    _ => smallest_three(word(rotation, 0)),
                },
                color: color(three(colors).map(|value| (value / 255.0 - 0.5) / 0.15)),
            }
        };
        for first in (0..self.head.count).step_by(PART) {
            check(cancel)?;
            let end = (first + PART).min(self.head.count);
            sink.add(Part {
                first,
                base: (first..end).map(|at| splat(at).pack()).collect(),
                harmonics: Vec::new(),
            })?;
        }
        Ok(())
    }

    fn harmonics(
        &self,
        source: &mut dyn Read,
        degree: u8,
        sink: &mut dyn Sink,
        cancel: &Cancel,
    ) -> Result<bool, DecodeError> {
        let degree = degree.min(self.head.degree);
        if degree == 0 {
            return Ok(true);
        }
        let size = coefficients(self.degree) * 3;
        records(source, self.head.count, size, cancel, |first, bytes| {
            let mut harmonics = Vec::with_capacity(bytes.len() / size * usize::from(degree) * 4);
            for splat in bytes.chunks_exact(size) {
                add_harmonics(&mut harmonics, degree, |number, color| {
                    (f32::from(splat[number * 3 + color]) - 128.0) / 128.0
                });
            }
            sink.add(Part {
                first,
                base: Vec::new(),
                harmonics,
            })
        })
    }
}

/// Of version 2: x, y and z, with a w that is never negative.
fn first_three(bytes: &[u8]) -> [f32; 4] {
    let [x, y, z] = [0, 1, 2].map(|side| f32::from(bytes[side]) / 127.5 - 1.0);
    let w = (1.0 - x * x - y * y - z * z).max(0.0).sqrt();
    [w, x, y, z]
}

/// The number of the largest part in the upper bits, then a sign and nine bits for the others.
fn smallest_three(mut word: u32) -> [f32; 4] {
    let largest = (word >> 30) as usize;
    let mut turn = [0.0; 4];
    let mut rest = 1.0;
    for side in (0..4).rev().filter(|side| *side != largest) {
        let size = (word & 511) as f32 / 511.0 * std::f32::consts::FRAC_1_SQRT_2;
        turn[side] = if word & 512 == 0 { size } else { -size };
        rest -= size * size;
        word >>= 10;
    }
    turn[largest] = rest.max(0.0).sqrt();
    let [x, y, z, w] = turn;
    [w, x, y, z]
}
