//! ZIP: the directory at the end, then one member. Nothing else is read.

use std::io::{self, Write};

use bzip2::read::BzDecoder;
use flate2::read::DeflateDecoder;
use fm_core::{DecodeError, FormatId};
use ruzstd::decoding::StreamingDecoder;

use super::file::{File, Gather};
use super::{MAX_MEMBERS, Member, Members};
use crate::input::{u16_le, u32_le};
use crate::rows::cut_off;

/// The end record, and the longest comment behind it.
const END: usize = 22;
const TAIL: u64 = END as u64 + 0xffff;
const MAX_DIRECTORY: u64 = 64 << 20;

pub struct Zip {
    members: Vec<Member>,
    places: Vec<Place>,
}

struct Place {
    /// Of the header in front of the data.
    offset: u64,
    packed: u64,
    method: u16,
}

const DEFLATE: u16 = 8;
const BZIP2: u16 = 12;
const ZSTD: u16 = 93;

fn unpack(method: u16, packed: &[u8], out: &mut impl Write) -> io::Result<u64> {
    match method {
        BZIP2 => io::copy(&mut BzDecoder::new(packed), out),
        ZSTD => {
            let file = StreamingDecoder::new(packed).map_err(io::Error::other)?;
            io::copy(&mut { file }, out)
        }
        _ => io::copy(&mut DeflateDecoder::new(packed), out),
    }
}

fn u64_le(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}

/// Where the directory is.
struct Directory {
    start: u64,
    size: u64,
    /// Bytes in front of the archive, for example of a program that unpacks it.
    shift: u64,
}

impl Directory {
    fn find(file: &File) -> Result<Self, DecodeError> {
        let len = file.len()?;
        let tail_start = len.saturating_sub(TAIL);
        let tail = file.part(tail_start, len - tail_start)?;
        let is_end = |at: &usize| {
            let comment = u16_le(&tail, at + 20).map_or(usize::MAX, usize::from);
            tail[*at..].starts_with(b"PK\x05\x06")
                && comment
                    .checked_add(at + END)
                    .is_some_and(|end| end <= tail.len())
        };
        let last = (tail.len() + 1).saturating_sub(END);
        let at = (0..last).rev().find(is_end);
        let at = at.ok_or_else(|| DecodeError::damaged("the archive has no directory"))?;
        let field = |offset| u32_le(&tail, at + offset).ok_or_else(cut_off);
        let (mut size, mut offset) = (u64::from(field(12)?), u64::from(field(16)?));
        let mut end = tail_start + at as u64;
        let is_large = u16_le(&tail, at + 10) == Some(u16::MAX)
            || size == u64::from(u32::MAX)
            || offset == u64::from(u32::MAX);
        if is_large && let Some(place) = end.checked_sub(20) {
            let locator = file.part(place, 20)?;
            if locator.starts_with(b"PK\x06\x07") {
                let place = u64_le(&locator, 8).ok_or_else(cut_off)?;
                let record = file.part(place, 56)?;
                if !record.starts_with(b"PK\x06\x06") {
                    return Err(DecodeError::damaged("the archive has no directory"));
                }
                size = u64_le(&record, 40).ok_or_else(cut_off)?;
                offset = u64_le(&record, 48).ok_or_else(cut_off)?;
                end = place;
            }
        }
        let start = end.checked_sub(size).ok_or_else(cut_off)?;
        let shift = start.checked_sub(offset).ok_or_else(cut_off)?;
        Ok(Self { start, size, shift })
    }
}

/// The large sizes that do not fit into the directory: unpacked, packed, offset.
fn large(extra: &[u8], fields: &mut [&mut u64; 3]) {
    let mut rest = extra;
    while let (Some(id), Some(len)) = (u16_le(rest, 0), u16_le(rest, 2)) {
        let Some(data) = rest.get(4..4 + usize::from(len)) else {
            return;
        };
        if id == 1 {
            let mut at = 0;
            for field in fields.iter_mut() {
                if **field == u64::from(u32::MAX)
                    && let Some(value) = u64_le(data, at)
                {
                    **field = value;
                    at += 8;
                }
            }
            return;
        }
        rest = &rest[4 + usize::from(len)..];
    }
}

impl Zip {
    pub fn open(file: &File) -> Result<Self, DecodeError> {
        let directory = Directory::find(file)?;
        if directory.size > MAX_DIRECTORY {
            return Err(DecodeError::TooLarge {
                needed: directory.size,
                allowed: MAX_DIRECTORY,
            });
        }
        let bytes = file.part(directory.start, directory.size)?;
        let mut zip = Self {
            members: Vec::new(),
            places: Vec::new(),
        };
        let mut rest = &bytes[..];
        while rest.starts_with(b"PK\x01\x02") && zip.members.len() < MAX_MEMBERS {
            // A directory that is damaged in the middle still has its first half.
            let Some(length) = zip.entry(rest, directory.shift) else {
                break;
            };
            rest = &rest[length..];
        }
        Ok(zip)
    }

    /// Takes in the first entry of `bytes` and returns its length.
    fn entry(&mut self, bytes: &[u8], shift: u64) -> Option<usize> {
        let (flags, method) = (u16_le(bytes, 8)?, u16_le(bytes, 10)?);
        let mut packed = u64::from(u32_le(bytes, 20)?);
        let mut size = u64::from(u32_le(bytes, 24)?);
        let mut offset = u64::from(u32_le(bytes, 42)?);
        let [name, extra, comment] = [28, 30, 32].map(|at| u16_le(bytes, at).map(usize::from));
        let extra_start = 46 + name?;
        let extra_end = extra_start + extra?;
        let end = extra_end + comment?;
        bytes.get(..end)?;
        large(
            &bytes[extra_start..extra_end],
            &mut [&mut size, &mut packed, &mut offset],
        );
        self.members.push(Member {
            // Old archives use the code page of their system. The digits, which give the order,
            // are the same in all of them.
            name: String::from_utf8_lossy(&bytes[46..extra_start]).into_owned(),
            size,
            locked: flags & 1 != 0,
        });
        self.places.push(Place {
            offset: offset.checked_add(shift)?,
            packed,
            method,
        });
        Some(end)
    }
}

impl Members for Zip {
    fn members(&self) -> &[Member] {
        &self.members
    }

    fn read(
        &self,
        file: &File,
        wanted: usize,
        _: bool,
        most: u64,
        take: &mut dyn FnMut(usize, Vec<u8>),
    ) -> Result<(), DecodeError> {
        let place = self.places.get(wanted).ok_or_else(cut_off)?;
        if place.packed > most {
            return Err(DecodeError::TooLarge {
                needed: place.packed,
                allowed: most,
            });
        }
        let header = file.part(place.offset, 30)?;
        if !header.starts_with(b"PK\x03\x04") {
            return Err(DecodeError::damaged("a page is not where it should be"));
        }
        let lengths = [26, 28].map(|at| u16_le(&header, at).map_or(0, u64::from));
        let start = place.offset + 30 + lengths[0] + lengths[1];
        let packed = file.part(start, place.packed)?;
        match place.method {
            0 => take(wanted, packed),
            DEFLATE | BZIP2 | ZSTD => {
                let mut left = most;
                let mut out = Gather::new(file, &mut left, most, true);
                let result = unpack(place.method, &packed, &mut out);
                let bytes = out.bytes;
                if let Err(error) = result {
                    let own = DecodeError::damaged(error.to_string());
                    let error = file.reason(own);
                    // The upper part of a picture is better than nothing.
                    if !matches!(error, DecodeError::Damaged { .. }) || bytes.is_empty() {
                        return Err(error);
                    }
                }
                take(wanted, bytes);
            }
            method => {
                let detail = format!("compression method {method}");
                return Err(DecodeError::unsupported(FormatId::Zip, detail));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use bzip2::read::BzEncoder;
    use flate2::read::DeflateEncoder;
    use ruzstd::encoding::{CompressionLevel, compress_to_vec};

    use super::*;

    #[test]
    fn every_method_gives_the_page_back() {
        let page = b"one line of a page, ".repeat(200);
        let read = |mut from: Box<dyn io::Read + '_>| {
            let mut packed = Vec::new();
            from.read_to_end(&mut packed).unwrap();
            packed
        };
        let small = read(Box::new(DeflateEncoder::new(&page[..], Default::default())));
        let bzip2 = read(Box::new(BzEncoder::new(&page[..], Default::default())));
        let zstd = compress_to_vec(&page[..], CompressionLevel::Fastest);
        for (method, packed) in [(DEFLATE, small), (BZIP2, bzip2), (ZSTD, zstd)] {
            assert!(packed.len() < page.len());
            let mut out = Vec::new();
            unpack(method, &packed, &mut out).unwrap();
            assert_eq!(out, page, "method {method}");
        }
    }
}
