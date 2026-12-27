//! Camera RAW files. Every camera stores its own finished JPEG in them, mostly at full size, and
//! that is what the viewer shows. The sensor data is not developed.

use std::collections::VecDeque;
use std::sync::Arc;

use bytes::Bytes;
use fm_core::{
    ByteSource, DecodeCtx, DecodeError, Decoder, DecoderCaps, DecoderId, FormatId, ImageReader,
    Orientation, Size,
};

use crate::input::Parts;
use crate::{input, jpeg};

/// With nothing larger from the directories, the whole file is searched.
const LARGE_EDGE: u32 = 1000;
const MAX_DIRECTORIES: usize = 64;
const MAX_ENTRIES: usize = 1024;

pub struct Raw;

impl Decoder for Raw {
    fn id(&self) -> DecoderId {
        DecoderId("raw.preview")
    }

    fn formats(&self) -> &'static [FormatId] {
        &[
            FormatId::Dng,
            FormatId::Cr2,
            FormatId::Cr3,
            FormatId::Nef,
            FormatId::Arw,
            FormatId::Raf,
            FormatId::Rw2,
            FormatId::Orf,
            FormatId::Pef,
            FormatId::Srw,
        ]
    }

    fn caps(&self) -> DecoderCaps {
        DecoderCaps::SCALED | DecoderCaps::PREVIEW
    }

    fn open(
        &self,
        src: Arc<dyn ByteSource>,
        ctx: &DecodeCtx,
    ) -> Result<Box<dyn ImageReader>, DecodeError> {
        let file = Parts::new(&*src, ctx)?;
        let format = fm_core::sniff(&file.head, None).format;
        let (mut found, orientation) = find(&file)?;
        let largest = found.iter().map(|jpeg| jpeg.size.long_edge()).max();
        if largest.is_none_or(|edge| edge < LARGE_EDGE) {
            let whole = input::read_whole(&*src, ctx)?;
            for jpeg in search(&whole, ctx)? {
                if !found.iter().any(|known| known.size == jpeg.size) {
                    found.push(jpeg);
                }
            }
        }
        found.sort_by_key(|jpeg| std::cmp::Reverse(jpeg.size.pixels()));
        let mut files = found.into_iter().map(|jpeg| jpeg.bytes);
        let main = files.next().ok_or_else(|| {
            DecodeError::unsupported(format, "the file holds no finished picture")
        })?;
        jpeg::embedded(main, files.collect(), format, orientation, ctx)
    }
}

struct Jpeg {
    size: Size,
    bytes: Bytes,
}

/// The pictures that the directories of the file name, and the orientation of the photo.
fn find(file: &Parts) -> Result<(Vec<Jpeg>, Orientation), DecodeError> {
    let head = &file.head[..];
    let mut found = Vec::new();
    let mut orientation = Orientation::Normal;
    if head.starts_with(b"FUJIFILMCCD-RAW") {
        let word = |at: usize| Some(u32::from_be_bytes(*head.get(at..)?.first_chunk()?));
        if let (Some(start), Some(len)) = (word(84), word(88)) {
            found.extend(jpeg_at(file, start.into(), len.into())?);
        }
        // This one knows its own orientation.
        return Ok((found, orientation));
    }
    if head.get(4..8) == Some(b"ftyp") {
        // Canon keeps the first directory of its older files in a box of its own.
        let start = head.windows(4).position(|name| name == b"CMT1");
        if let Some(tiff) = start.and_then(|start| Tiff::new(file, start as u64 + 4)) {
            let first = tiff.directory(tiff.first)?;
            orientation = first.map(|d| d.orientation()).unwrap_or_default();
        }
        return Ok((found, orientation));
    }
    let Some(tiff) = Tiff::new(file, 0) else {
        return Ok((found, orientation));
    };
    let mut waiting = VecDeque::from([tiff.first]);
    let mut seen = Vec::new();
    while let Some(offset) = waiting.pop_front() {
        if offset == 0 || seen.contains(&offset) || seen.len() >= MAX_DIRECTORIES {
            continue;
        }
        seen.push(offset);
        let Some(directory) = tiff.directory(offset)? else {
            continue;
        };
        if offset == tiff.first {
            orientation = directory.orientation();
        }
        for (start, len) in directory.pictures(&tiff)? {
            found.extend(jpeg_at(file, start, len)?);
        }
        const SUB_DIRECTORIES: u16 = 0x14a;
        const EXIF: u16 = 0x8769;
        for tag in [SUB_DIRECTORIES, EXIF] {
            waiting.extend(directory.values(&tiff, tag)?.into_iter().map(u64::from));
        }
        waiting.push_back(directory.next);
    }
    Ok((found, orientation))
}

struct Tiff<'a> {
    file: &'a Parts<'a>,
    /// All offsets count from here.
    base: u64,
    big_endian: bool,
    first: u64,
}

struct Entry {
    tag: u16,
    kind: u16,
    count: u32,
    /// The value itself when it has four bytes or less, else its offset.
    value: [u8; 4],
}

struct Directory {
    entries: Vec<Entry>,
    next: u64,
    big_endian: bool,
}

impl<'a> Tiff<'a> {
    fn new(file: &'a Parts<'a>, base: u64) -> Option<Self> {
        let start = file.head.get(usize::try_from(base).ok()?..)?;
        let mut tiff = Self {
            file,
            base,
            big_endian: match start.get(..2)? {
                b"II" => false,
                b"MM" => true,
                _ => return None,
            },
            first: 0,
        };
        tiff.first = word(start.get(4..8)?, tiff.big_endian).into();
        Some(tiff)
    }

    fn part(&self, offset: u64, len: usize) -> Result<Option<Bytes>, DecodeError> {
        self.file.part(self.base.saturating_add(offset), len)
    }

    fn directory(&self, offset: u64) -> Result<Option<Directory>, DecodeError> {
        let Some(count) = self.part(offset, 2)? else {
            return Ok(None);
        };
        let count = usize::from(short(&count, self.big_endian));
        if count > MAX_ENTRIES {
            return Ok(None);
        }
        let Some(bytes) = self.part(offset + 2, count * 12)? else {
            return Ok(None);
        };
        let entry = |bytes: &[u8; 12]| Entry {
            tag: short(&bytes[..2], self.big_endian),
            kind: short(&bytes[2..4], self.big_endian),
            count: word(&bytes[4..8], self.big_endian),
            value: [bytes[8], bytes[9], bytes[10], bytes[11]],
        };
        let next = self.part(offset + 2 + count as u64 * 12, 4)?;
        Ok(Some(Directory {
            entries: bytes.as_chunks().0.iter().map(entry).collect(),
            next: next.map_or(0, |next| word(&next, self.big_endian).into()),
            big_endian: self.big_endian,
        }))
    }
}

impl Directory {
    fn entry(&self, tag: u16) -> Option<&Entry> {
        self.entries.iter().find(|entry| entry.tag == tag)
    }

    /// The first numbers of an entry.
    fn values(&self, tiff: &Tiff, tag: u16) -> Result<Vec<u32>, DecodeError> {
        let Some(entry) = self.entry(tag) else {
            return Ok(Vec::new());
        };
        const SHORT: u16 = 3;
        const LONG: u16 = 4;
        const DIRECTORY: u16 = 13;
        let bytes = match entry.kind {
            SHORT => 2,
            LONG | DIRECTORY => 4,
            _ => return Ok(Vec::new()),
        };
        let len = entry.count.min(16) as usize * bytes;
        let stored = if len <= 4 {
            Some(Bytes::copy_from_slice(&entry.value[..len]))
        } else {
            tiff.part(word(&entry.value, self.big_endian).into(), len)?
        };
        let stored = stored.unwrap_or_default();
        Ok(stored
            .chunks_exact(bytes)
            .map(|value| match value.len() {
                2 => short(value, self.big_endian).into(),
                _ => word(value, self.big_endian),
            })
            .collect())
    }

    fn orientation(&self) -> Orientation {
        let entry = self.entry(0x112);
        let value = entry.map(|entry| short(&entry.value[..2], self.big_endian));
        value.map_or(Orientation::Normal, |value| {
            Orientation::from_exif(value.into())
        })
    }

    /// Offset in the file and length of what may be a JPEG.
    fn pictures(&self, tiff: &Tiff) -> Result<Vec<(u64, u64)>, DecodeError> {
        let mut found = Vec::new();
        let mut add = |start: u32, len: u32| {
            found.push((tiff.base + u64::from(start), u64::from(len)));
        };
        // The fields for a thumbnail, and the strips of a picture. Some cameras use one for the
        // other. The data says whether it is one.
        for (start, len) in [(0x201, 0x202), (0x111, 0x117)] {
            let (start, len) = (self.values(tiff, start)?, self.values(tiff, len)?);
            if let ([start], [len]) = (&start[..], &len[..]) {
                add(*start, *len);
            }
        }
        const PANASONIC_JPEG: u16 = 0x2e;
        if let Some(entry) = self.entry(PANASONIC_JPEG).filter(|entry| entry.count > 4) {
            add(word(&entry.value, self.big_endian), entry.count);
        }
        const MAKER_NOTE: u16 = 0x927c;
        if let Some(entry) = self.entry(MAKER_NOTE).filter(|entry| entry.count > 16) {
            let start = tiff.base + u64::from(word(&entry.value, self.big_endian));
            found.extend(olympus(tiff.file, start)?);
        }
        Ok(found)
    }
}

/// Olympus names its preview only in the private part of the file.
fn olympus(file: &Parts, start: u64) -> Result<Option<(u64, u64)>, DecodeError> {
    let Some(head) = file.part(start, 16)? else {
        return Ok(None);
    };
    let (order, first) = if head.starts_with(b"OLYMPUS\0") {
        (&head[8..10], 12)
    } else if head.starts_with(b"OM SYSTEM\0") {
        (&head[12..14], 16)
    } else {
        return Ok(None);
    };
    let tiff = Tiff {
        file,
        base: start,
        big_endian: order == b"MM",
        first,
    };
    const CAMERA_SETTINGS: u16 = 0x2020;
    let Some(note) = tiff.directory(first)? else {
        return Ok(None);
    };
    // The type of this entry is different from camera to camera, the offset is not.
    let settings = note.entry(CAMERA_SETTINGS);
    let settings = settings.map(|entry| word(&entry.value, tiff.big_endian).into());
    let Some(settings) = settings.map(|at| tiff.directory(at)).transpose()?.flatten() else {
        return Ok(None);
    };
    let (at, len) = (
        settings.values(&tiff, 0x101)?,
        settings.values(&tiff, 0x102)?,
    );
    Ok(match (&at[..], &len[..]) {
        ([at], [len]) => Some((start + u64::from(*at), u64::from(*len))),
        _ => None,
    })
}

fn short(bytes: &[u8], big_endian: bool) -> u16 {
    let bytes = bytes.first_chunk().copied().unwrap_or_default();
    if big_endian {
        u16::from_be_bytes(bytes)
    } else {
        u16::from_le_bytes(bytes)
    }
}

fn word(bytes: &[u8], big_endian: bool) -> u32 {
    let bytes = bytes.first_chunk().copied().unwrap_or_default();
    if big_endian {
        u32::from_be_bytes(bytes)
    } else {
        u32::from_le_bytes(bytes)
    }
}

/// `None` when there is no JPEG that a viewer can show. Sensor data is often lossless JPEG.
fn jpeg_at(file: &Parts, start: u64, len: u64) -> Result<Option<Jpeg>, DecodeError> {
    let Ok(len) = usize::try_from(len) else {
        return Ok(None);
    };
    // The size stands behind the metadata, of which only the headers are read.
    let mut at = 2;
    match file.part(start, 4)? {
        Some(head) if head.starts_with(&[0xff, 0xd8, 0xff]) => {}
        _ => return Ok(None),
    }
    let size = loop {
        if at + 10 > len {
            return Ok(None);
        }
        let Some(segment) = file.part(start + at as u64, 10)? else {
            return Ok(None);
        };
        match segment_size(&segment) {
            Segment::Frame(size) => break size,
            Segment::Other(bytes) => at += bytes,
            Segment::Nothing => return Ok(None),
        }
    };
    let bytes = file.part(start, len)?;
    Ok(bytes.map(|bytes| Jpeg { size, bytes }))
}

enum Segment {
    /// The header of a picture with 8 bits.
    Frame(Size),
    /// Its length together with the marker.
    Other(usize),
    Nothing,
}

fn segment_size(bytes: &[u8]) -> Segment {
    let [0xff, marker, high, low, rest @ ..] = bytes else {
        return Segment::Nothing;
    };
    match (marker, rest) {
        (0xff, _) => Segment::Other(1),
        // Baseline, extended and progressive.
        (0xc0..=0xc2, [8, h1, h0, w1, w0, ..]) => {
            let side = |high: &u8, low: &u8| u32::from(u16::from_be_bytes([*high, *low]));
            let size = Size::new(side(w1, w0), side(h1, h0));
            if size.is_empty() {
                Segment::Nothing
            } else {
                Segment::Frame(size)
            }
        }
        // Lossless files, those with other bit depths, and the start of the data.
        (0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xda | 0x00..=0xbf, _) => {
            Segment::Nothing
        }
        _ => Segment::Other(2 + usize::from(u16::from_be_bytes([*high, *low]))),
    }
}

/// Looks at every place where a JPEG may start. For files whose directories are private.
fn search(bytes: &Bytes, ctx: &DecodeCtx) -> Result<Vec<Jpeg>, DecodeError> {
    let mut found = Vec::new();
    let mut at = 0;
    let mut checked = 0;
    while let Some(start) = bytes[at..].windows(3).position(|w| w == [0xff, 0xd8, 0xff]) {
        let start = at + start;
        if start - checked > 1 << 20 {
            ctx.check()?;
            checked = start;
        }
        at = match extent(&bytes[start..]) {
            Some((size, len)) => {
                found.push(Jpeg {
                    size,
                    bytes: bytes.slice(start..start + len),
                });
                start + len
            }
            None => start + 2,
        };
    }
    Ok(found)
}

/// Size and length of the JPEG at the start of `bytes`.
fn extent(bytes: &[u8]) -> Option<(Size, usize)> {
    let mut at = 2;
    let size = loop {
        match segment_size(bytes.get(at..)?) {
            Segment::Frame(size) => break size,
            Segment::Other(len) => at += len,
            Segment::Nothing => return None,
        }
    };
    loop {
        match *bytes.get(at..)? {
            [0xff, 0xd9, ..] => return Some((size, at + 2)),
            // The data of a scan, where 0xff is followed by zero or a restart marker.
            [0xff, 0x00 | 0xd0..=0xd7, ..] => at += 2,
            [0xff, 0xff, ..] => at += 1,
            [0xff, _, high, low, ..] => at += 2 + usize::from(u16::from_be_bytes([high, low])),
            // The file ends inside a marker.
            [0xff, ..] | [] => return None,
            [_, ..] => {
                at += bytes[at..].iter().position(|byte| *byte == 0xff)?;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_that_ends_inside_a_marker_has_no_extent() {
        let head = [0xff, 0xd8, 0xff, 0xc0, 0, 8, 8, 0, 4, 0, 4, 0];
        assert_eq!(
            extent(&[&head[..], &[1, 2, 0xff, 0xd9]].concat()),
            Some((Size::new(4, 4), 16))
        );
        for end in [&[1, 0xff][..], &[1, 0xff, 0xe0], &[1, 0xff, 0xe0, 0], &[1]] {
            assert_eq!(extent(&[&head[..], end].concat()), None);
        }
    }
}
