//! Tags of songs that are not playing: title, artist, album, number and length, from ID3, FLAC,
//! Ogg, MP4 and WAV files. The player knows them for the file that is open.
//!
//! Reads a few small parts of the file, and never a cover.

use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::time::Duration;

/// No title is longer.
const LONGEST_TEXT: u64 = 64 << 10;
/// Comments of an Ogg file can have a cover before the title.
const LONGEST_PACKET: usize = 4 << 20;
/// Of an old kind of ID3 tag that has to be read as a whole.
const LONGEST_TAG: u64 = 1 << 20;
/// More parts than any file has.
const MOST_PARTS: usize = 10_000;

/// What the file does not say is `None`.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Tags {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    /// On its album.
    pub number: Option<u32>,
    pub length: Option<Duration>,
}

/// Reads the tags of a song. A file of another kind has none.
pub fn read_tags<R: Read + Seek>(file: &mut R) -> io::Result<Tags> {
    let mut tags = Tags::default();
    let mut start = 0;
    // One tag can follow another.
    while let Some(end) = id3(file, start, &mut tags)? {
        start = end;
    }
    let mut magic = [0; 12];
    file.seek(SeekFrom::Start(start))?;
    let count = fill(file, &mut magic)?;
    match &magic {
        _ if count < 4 => {}
        [b'f', b'L', b'a', b'C', ..] => flac(file, start + 4, &mut tags)?,
        [b'O', b'g', b'g', b'S', ..] => ogg(file, start, &mut tags)?,
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'A', b'V', b'E'] => {
            wav(file, start + 12, &mut tags)?;
        }
        [_, _, _, _, b'f', b't', b'y', b'p', ..] => {
            let end = file.seek(SeekFrom::End(0))?;
            mp4(file, start..end, 0, &mut tags)?;
        }
        _ => mpeg(file, start, &mut tags)?,
    }
    Ok(tags)
}

impl Tags {
    fn set(&mut self, what: Field, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        let place = match what {
            Field::Title => &mut self.title,
            Field::Artist => &mut self.artist,
            Field::Album => &mut self.album,
            Field::Number => {
                // `3/12`
                let number = text
                    .split('/')
                    .next()
                    .and_then(|text| text.trim().parse().ok());
                self.number = self.number.or(number);
                return;
            }
        };
        place.get_or_insert_with(|| text.to_owned());
    }

    fn set_length(&mut self, units: u64, per_second: u64) {
        if per_second > 0 && units > 0 && self.length.is_none() {
            let seconds = units as f64 / per_second as f64;
            self.length = Duration::try_from_secs_f64(seconds).ok();
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Field {
    Title,
    Artist,
    Album,
    Number,
}

/// Reads as much as there is.
fn fill(file: &mut impl Read, mut into: &mut [u8]) -> io::Result<usize> {
    let mut count = 0;
    while !into.is_empty() {
        match file.read(into) {
            Ok(0) => break,
            Ok(read) => {
                count += read;
                into = &mut into[read..];
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(count)
}

/// The bytes at a place, fewer at the end of the file.
fn bytes(file: &mut (impl Read + Seek), at: u64, count: u64) -> io::Result<Vec<u8>> {
    file.seek(SeekFrom::Start(at))?;
    let mut data = Vec::new();
    file.take(count).read_to_end(&mut data)?;
    Ok(data)
}

fn be(data: &[u8]) -> u64 {
    data.iter().fold(0, |all, byte| all << 8 | u64::from(*byte))
}

fn le(data: &[u8]) -> u64 {
    data.iter()
        .rev()
        .fold(0, |all, byte| all << 8 | u64::from(*byte))
}

/// Seven bits of each byte.
fn syncsafe(data: &[u8]) -> u64 {
    data.iter()
        .fold(0, |all, byte| all << 7 | u64::from(byte & 0x7F))
}

/// Reads an ID3v2 tag at this place and returns where it ends. `None` when there is none.
fn id3<R: Read + Seek>(file: &mut R, start: u64, tags: &mut Tags) -> io::Result<Option<u64>> {
    let head = bytes(file, start, 10)?;
    let [b'I', b'D', b'3', version @ 2..=4, _, flags, size @ ..] = &head[..] else {
        return Ok(None);
    };
    if size.len() < 4 {
        return Ok(None);
    }
    let (from, size) = (start + 10, syncsafe(size));
    let end = from + size;
    if flags & 0x80 != 0 && *version < 4 {
        // Every FF in it is followed by a zero that does not count.
        let data = bytes(file, from, size.min(LONGEST_TAG))?;
        let mut plain = Vec::with_capacity(data.len());
        for byte in data {
            if byte != 0 || plain.last() != Some(&0xFF) {
                plain.push(byte);
            }
        }
        let until = plain.len() as u64;
        frames(&mut Cursor::new(plain), 0..until, *version, *flags, tags)?;
    } else {
        frames(file, from..end, *version, *flags, tags)?;
    }
    let footer = if flags & 0x10 != 0 { 10 } else { 0 };
    Ok(Some(end + footer))
}

fn frames<R: Read + Seek>(
    file: &mut R,
    range: std::ops::Range<u64>,
    version: u8,
    flags: u8,
    tags: &mut Tags,
) -> io::Result<()> {
    let mut at = range.start;
    if flags & 0x40 != 0 && version > 2 {
        let size = bytes(file, at, 4)?;
        at += if version == 4 {
            syncsafe(&size)
        } else {
            be(&size) + 4
        };
    }
    let (name_len, head_len) = if version == 2 { (3, 6) } else { (4, 10) };
    for _ in 0..MOST_PARTS {
        if at + head_len >= range.end {
            break;
        }
        let head = bytes(file, at, head_len)?;
        if head.len() < head_len as usize || head[0] == 0 {
            break;
        }
        let (name, rest) = head.split_at(name_len);
        let size = match version {
            2 => be(&rest[..3]),
            3 => be(&rest[..4]),
            _ => syncsafe(&rest[..4]),
        };
        at += head_len;
        let field = match name {
            b"TIT2" | b"TT2" => Some(Field::Title),
            b"TPE1" | b"TP1" => Some(Field::Artist),
            b"TALB" | b"TAL" => Some(Field::Album),
            b"TRCK" | b"TRK" => Some(Field::Number),
            _ => None,
        };
        if let Some(field) = field.filter(|_| size <= LONGEST_TEXT) {
            tags.set(field, &id3_text(&bytes(file, at, size)?));
        }
        at += size;
    }
    Ok(())
}

/// The first text of a frame, whose first byte names the encoding.
fn id3_text(data: &[u8]) -> String {
    let Some((encoding, data)) = data.split_first() else {
        return String::new();
    };
    let wide = |read: fn([u8; 2]) -> u16, data: &[u8]| {
        let (pairs, _) = data.as_chunks::<2>();
        let units: Vec<u16> = pairs
            .iter()
            .map(|pair| read(*pair))
            .take_while(|unit| *unit != 0)
            .collect();
        String::from_utf16_lossy(&units)
    };
    let narrow = data.split(|byte| *byte == 0).next().unwrap_or_default();
    match (encoding, data) {
        (1, [0xFE, 0xFF, data @ ..]) | (2, data) => wide(u16::from_be_bytes, data),
        (1, [0xFF, 0xFE, data @ ..]) | (1, data) => wide(u16::from_le_bytes, data),
        (3, _) => String::from_utf8_lossy(narrow).into_owned(),
        _ => latin(narrow),
    }
}

/// Files often have UTF-8 where the standard wants Latin-1.
fn latin(data: &[u8]) -> String {
    match std::str::from_utf8(data) {
        Ok(text) => text.to_owned(),
        Err(_) => data.iter().map(|byte| char::from(*byte)).collect(),
    }
}

/// The sound of an MP3 file: its length, and the short tag at the end for what is missing.
fn mpeg<R: Read + Seek>(file: &mut R, start: u64, tags: &mut Tags) -> io::Result<()> {
    let mut end = file.seek(SeekFrom::End(0))?;
    if let Some(at) = end.checked_sub(128) {
        let old = bytes(file, at, 128)?;
        if let Some(rest) = old.strip_prefix(b"TAG").filter(|rest| rest.len() == 125) {
            end = at;
            let text = |from: usize| {
                let field = &rest[from..from + 30];
                latin(field.split(|byte| *byte == 0).next().unwrap_or_default())
            };
            tags.set(Field::Title, &text(0));
            tags.set(Field::Artist, &text(30));
            tags.set(Field::Album, &text(60));
            if rest[122] == 0 && rest[123] != 0 {
                tags.number = tags.number.or(Some(rest[123].into()));
            }
        }
    }
    let data = bytes(file, start, 64 << 10)?;
    let found = (0..data.len().saturating_sub(4)).find_map(|at| {
        let frame = Frame::read(&data[at..])?;
        // The next one has to follow, or these bytes mean something else.
        let next = data.get(at + frame.bytes..);
        let fits = next.is_none_or(|next| next.len() < 4 || Frame::read(next).is_some());
        fits.then_some((at, frame))
    });
    let Some((at, frame)) = found else {
        return Ok(());
    };
    let inside = &data[at..];
    let xing = inside.get(4 + frame.side..).unwrap_or_default();
    if let [b'X', b'i', b'n', b'g', rest @ ..] | [b'I', b'n', b'f', b'o', rest @ ..] = xing
        && rest.len() >= 8
        && rest[3] & 1 != 0
    {
        let count = be(&rest[4..8]);
        tags.set_length(count * frame.samples, frame.rate);
    } else if let Some([b'V', b'B', b'R', b'I', rest @ ..]) = inside.get(36..)
        && rest.len() >= 14
    {
        tags.set_length(be(&rest[10..14]) * frame.samples, frame.rate);
    }
    // Every second has the same number of bytes.
    let sound = end.saturating_sub(start + at as u64);
    tags.set_length(sound * 8, frame.bits);
    Ok(())
}

/// The head of a piece of MPEG sound.
struct Frame {
    /// Per second.
    bits: u64,
    rate: u64,
    samples: u64,
    bytes: usize,
    /// Of the part before a Xing header.
    side: usize,
}

impl Frame {
    fn read(data: &[u8]) -> Option<Self> {
        let [0xFF, second, third, fourth, ..] = *data else {
            return None;
        };
        if second & 0xE0 != 0xE0 {
            return None;
        }
        // 3 is MPEG 1, 2 is MPEG 2 and 0 is MPEG 2.5.
        let version = second >> 3 & 3;
        let layer = 4 - (second >> 1 & 3);
        let (bits, rate) = (usize::from(third >> 4), usize::from(third >> 2 & 3));
        if version == 1 || layer == 4 || bits == 0 || bits == 15 || rate == 3 {
            return None;
        }
        let is_first = version == 3;
        let table: [u64; 14] = match (is_first, layer) {
            (true, 1) => [
                32, 64, 96, 128, 160, 192, 224, 256, 288, 320, 352, 384, 416, 448,
            ],
            (true, 2) => [
                32, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384,
            ],
            (true, _) => [
                32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
            ],
            (false, 1) => [
                32, 48, 56, 64, 80, 96, 112, 128, 144, 160, 176, 192, 224, 256,
            ],
            (false, _) => [8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160],
        };
        let bits = table[bits - 1] * 1000;
        let shift = match version {
            3 => 0,
            2 => 1,
            _ => 2,
        };
        let rate = [44_100_u64, 48_000, 32_000][rate] >> shift;
        let padding = u64::from(third >> 1 & 1);
        let (samples, bytes) = match layer {
            1 => (384, (12 * bits / rate + padding) * 4),
            3 if !is_first => (576, 72 * bits / rate + padding),
            _ => (1152, 144 * bits / rate + padding),
        };
        let is_mono = fourth >> 6 == 3;
        let side = match (is_first, is_mono) {
            (true, false) => 32,
            (true, true) | (false, false) => 17,
            (false, true) => 9,
        };
        Some(Self {
            bits,
            rate,
            samples,
            bytes: bytes as usize,
            side,
        })
    }
}

fn flac<R: Read + Seek>(file: &mut R, start: u64, tags: &mut Tags) -> io::Result<()> {
    let mut at = start;
    for _ in 0..MOST_PARTS {
        let head = bytes(file, at, 4)?;
        let [kind, size @ ..] = &head[..] else { break };
        if size.len() < 3 {
            break;
        }
        let size = be(size);
        match kind & 0x7F {
            0 => {
                let data = bytes(file, at + 4, 18)?;
                if data.len() == 18 {
                    let rate = be(&data[10..13]) >> 4;
                    let samples = be(&data[13..18]) & 0xF_FFFF_FFFF;
                    tags.set_length(samples, rate);
                }
            }
            4 => comments(&bytes(file, at + 4, size.min(LONGEST_PACKET as u64))?, tags),
            _ => {}
        }
        if kind & 0x80 != 0 {
            break;
        }
        at += 4 + size;
    }
    Ok(())
}

/// `TITLE=...`, as in FLAC and Ogg files.
fn comments(data: &[u8], tags: &mut Tags) {
    fn next<'a>(data: &mut &'a [u8]) -> Option<&'a [u8]> {
        let (size, rest) = data.split_at_checked(4)?;
        let (text, rest) = rest.split_at_checked(usize::try_from(le(size)).ok()?)?;
        *data = rest;
        Some(text)
    }
    let mut data = data;
    // The name of the program comes first, then the number of comments.
    if next(&mut data).is_none() {
        return;
    }
    data = data.get(4..).unwrap_or_default();
    while let Some(comment) = next(&mut data) {
        let Some(cut) = comment.iter().position(|byte| *byte == b'=') else {
            continue;
        };
        let field = match comment[..cut].to_ascii_uppercase().as_slice() {
            b"TITLE" => Field::Title,
            b"ARTIST" => Field::Artist,
            b"ALBUM" => Field::Album,
            b"TRACKNUMBER" => Field::Number,
            _ => continue,
        };
        tags.set(field, &String::from_utf8_lossy(&comment[cut + 1..]));
    }
}

fn ogg<R: Read + Seek>(file: &mut R, start: u64, tags: &mut Tags) -> io::Result<()> {
    let mut packets = vec![Vec::new()];
    let mut at = start;
    // The first packet says what it is, the second has the comments.
    'pages: for _ in 0..MOST_PARTS {
        let head = bytes(file, at, 27)?;
        if head.len() < 27 || !head.starts_with(b"OggS") {
            break;
        }
        let sizes = bytes(file, at + 27, head[26].into())?;
        let size = sizes.iter().map(|size| u64::from(*size)).sum::<u64>();
        let from = at + 27 + sizes.len() as u64;
        let data = bytes(file, from, size)?;
        let mut rest = &data[..];
        for size in sizes {
            let (part, after) = rest.split_at(rest.len().min(size.into()));
            rest = after;
            if let Some(packet) = packets.last_mut() {
                packet.extend_from_slice(part);
                if packet.len() > LONGEST_PACKET {
                    break 'pages;
                }
            }
            if size < 255 {
                if packets.len() == 2 {
                    break 'pages;
                }
                packets.push(Vec::new());
            }
        }
        at = from + size;
    }
    let [first, second, ..] = &packets[..] else {
        return Ok(());
    };
    let (rate, skipped) = if first.starts_with(b"OpusHead") && first.len() >= 12 {
        comments(second.strip_prefix(b"OpusTags").unwrap_or_default(), tags);
        (48_000, le(&first[10..12]))
    } else if first.starts_with(b"\x01vorbis") && first.len() >= 16 {
        comments(second.strip_prefix(b"\x03vorbis").unwrap_or_default(), tags);
        (le(&first[12..16]), 0)
    } else {
        return Ok(());
    };
    // The last page knows how many samples came before its end.
    let end = file.seek(SeekFrom::End(0))?;
    let data = bytes(file, end.saturating_sub(64 << 10).max(start), 64 << 10)?;
    let last = data.windows(4).rposition(|four| four == b"OggS");
    if let Some(samples) = last.and_then(|last| data.get(last + 6..last + 14)) {
        tags.set_length(le(samples).saturating_sub(skipped), rate);
    }
    Ok(())
}

fn wav<R: Read + Seek>(file: &mut R, start: u64, tags: &mut Tags) -> io::Result<()> {
    let (mut at, mut rate) = (start, 0);
    for _ in 0..MOST_PARTS {
        let head = bytes(file, at, 8)?;
        if head.len() < 8 {
            break;
        }
        let size = le(&head[4..]);
        match &head[..4] {
            b"fmt " => {
                let data = bytes(file, at + 8, 12)?;
                rate = data.get(8..12).map_or(0, le);
            }
            b"data" => tags.set_length(size, rate),
            b"LIST" if size <= LONGEST_TEXT => info(&bytes(file, at + 8, size)?, tags),
            _ => {}
        }
        at += 8 + size + size % 2;
    }
    Ok(())
}

fn info(data: &[u8], tags: &mut Tags) {
    let mut data = data.strip_prefix(b"INFO").unwrap_or_default();
    while let Some((head, rest)) = data.split_at_checked(8) {
        let size = (le(&head[4..]) as usize).min(rest.len());
        let field = match &head[..4] {
            b"INAM" => Some(Field::Title),
            b"IART" => Some(Field::Artist),
            b"IPRD" => Some(Field::Album),
            b"ITRK" => Some(Field::Number),
            _ => None,
        };
        if let Some(field) = field {
            let text = rest[..size].split(|byte| *byte == 0).next();
            tags.set(field, &latin(text.unwrap_or_default()));
        }
        data = rest.get(size + size % 2..).unwrap_or_default();
    }
}

fn mp4<R: Read + Seek>(
    file: &mut R,
    range: std::ops::Range<u64>,
    depth: u32,
    tags: &mut Tags,
) -> io::Result<()> {
    let mut at = range.start;
    for _ in 0..MOST_PARTS {
        if at + 8 > range.end {
            break;
        }
        let head = bytes(file, at, 16)?;
        if head.len() < 8 {
            break;
        }
        let (size, inside) = match be(&head[..4]) {
            0 => (range.end - at, 8),
            1 if head.len() == 16 => (be(&head[8..]), 16),
            size => (size, 8),
        };
        if size < inside || size > range.end - at {
            break;
        }
        let (from, end) = (at + inside, at + size);
        let field = match &head[4..8] {
            b"\xA9nam" => Some(Field::Title),
            b"\xA9ART" => Some(Field::Artist),
            b"\xA9alb" => Some(Field::Album),
            b"trkn" => Some(Field::Number),
            _ => None,
        };
        match &head[4..8] {
            b"moov" | b"udta" | b"ilst" if depth < 6 => mp4(file, from..end, depth + 1, tags)?,
            b"meta" if depth < 6 => {
                // QuickTime leaves the version out.
                let is_plain = bytes(file, from + 4, 4)? == b"hdlr";
                let from = if is_plain { from } else { from + 4 };
                mp4(file, from..end, depth + 1, tags)?;
            }
            b"mvhd" => {
                let data = bytes(file, from, 32)?;
                let (rate, length) = match data.first() {
                    Some(1) => (data.get(20..24), data.get(24..32)),
                    _ => (data.get(12..16), data.get(16..20)),
                };
                if let (Some(rate), Some(length)) = (rate, length) {
                    tags.set_length(be(length), be(rate));
                }
            }
            _ => {}
        }
        // A `data` box: its size and name, a type and a language of four bytes each.
        if let Some(field) = field.filter(|_| size <= LONGEST_TEXT) {
            let data = bytes(file, from, end - from)?;
            let value = data.get(16..).unwrap_or_default();
            match field {
                Field::Number => {
                    let number = value.get(2..4).map(be).filter(|number| *number > 0);
                    let number = number.and_then(|number| u32::try_from(number).ok());
                    tags.number = tags.number.or(number);
                }
                _ => tags.set(field, &String::from_utf8_lossy(value)),
            }
        }
        at = end;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(data: &[u8]) -> Tags {
        read_tags(&mut Cursor::new(data)).unwrap()
    }

    fn opening(length: Duration) -> Tags {
        Tags {
            title: Some("Öffnung".into()),
            artist: Some("Anna".into()),
            album: Some("Live".into()),
            number: Some(3),
            length: Some(length),
        }
    }

    fn id3_frame(name: &str, encoding: u8, text: &[u8]) -> Vec<u8> {
        let mut frame = name.as_bytes().to_vec();
        frame.extend((text.len() as u32 + 1).to_be_bytes());
        frame.extend([0, 0, encoding]);
        frame.extend(text);
        frame
    }

    fn vorbis_comments() -> Vec<u8> {
        let mut data = Vec::new();
        for text in [
            "maker",
            "",
            "title=Öffnung",
            "ARTIST=Anna",
            "Album=Live",
            "TRACKNUMBER=03",
        ] {
            if text.is_empty() {
                data.extend(4_u32.to_le_bytes());
            } else {
                data.extend((text.len() as u32).to_le_bytes());
                data.extend(text.as_bytes());
            }
        }
        data
    }

    #[test]
    fn an_mp3_file_has_id3_tags_and_frames_of_one_size() {
        let title: Vec<u8> = [0xFEFF]
            .into_iter()
            .chain("Öffnung".encode_utf16())
            .flat_map(u16::to_le_bytes)
            .collect();
        let frames = [
            id3_frame("APIC", 0, &[7; 70_000]),
            id3_frame("TIT2", 1, &title),
            id3_frame("TPE1", 0, b"Anna\0Other"),
            id3_frame("TALB", 3, b"Live"),
            id3_frame("TRCK", 0, b"3/12"),
        ]
        .concat();
        let size = frames.len() as u32;
        let size = [21, 14, 7, 0].map(|shift| (size >> shift & 0x7F) as u8);
        let mut file = [&b"ID3\x03\0\0"[..], &size, &frames].concat();
        // 128 kbit/s at 44.1 kHz without padding: 417 bytes.
        let mut frame = vec![0xFF, 0xFB, 0x90, 0x00];
        frame.resize(417, 0);
        file.extend(frame.repeat(100));
        let length = Duration::from_secs_f64(41_700.0 * 8.0 / 128_000.0);
        assert_eq!(read(&file), opening(length));
    }

    #[test]
    fn a_flac_file_has_comments() {
        let mut info = vec![0; 34];
        // 44100 Hz, two channels of 16 bits, ten seconds.
        let bits = 44_100_u64 << 44 | 1 << 41 | 15 << 36 | 441_000;
        info[10..18].copy_from_slice(&bits.to_be_bytes());
        let block = |kind: u8, data: &[u8]| {
            let size = (data.len() as u32).to_be_bytes();
            [&[kind][..], &size[1..], data].concat()
        };
        let last = block(0x84, &vorbis_comments());
        let file = [b"fLaC".to_vec(), block(0, &info), last].concat();
        assert_eq!(read(&file), opening(Duration::from_secs(10)));
    }

    #[test]
    fn an_opus_file_counts_its_samples() {
        let page = |samples: u64, data: &[u8]| {
            let mut page = b"OggS\0\0".to_vec();
            page.extend(samples.to_le_bytes());
            page.extend([0; 12]);
            page.extend([1, data.len() as u8]);
            page.extend(data);
            page
        };
        let head = b"OpusHead\x01\x02\x38\x01\0\0\0\0\0\0\0";
        let tags = [b"OpusTags".to_vec(), vorbis_comments()].concat();
        let file = [page(0, head), page(0, &tags), page(96_312, b"sound")].concat();
        assert_eq!(read(&file), opening(Duration::from_secs(2)));
    }

    #[test]
    fn an_mp4_file_has_boxes() {
        let atom = |name: &[u8], parts: &[&[u8]]| {
            let data = parts.concat();
            let size = (data.len() as u32 + 8).to_be_bytes();
            [&size[..], name, &data].concat()
        };
        let value = |data: &[u8]| atom(b"data", &[&[0, 0, 0, 1, 0, 0, 0, 0], data]);
        let ilst = atom(
            b"ilst",
            &[
                &atom(b"\xA9nam", &[&value("Öffnung".as_bytes())]),
                &atom(b"\xA9ART", &[&value(b"Anna")]),
                &atom(b"\xA9alb", &[&value(b"Live")]),
                &atom(b"trkn", &[&value(&[0, 0, 0, 3, 0, 12, 0, 0])]),
            ],
        );
        let meta = atom(b"meta", &[&[0; 4], &atom(b"hdlr", &[&[0; 25]]), &ilst]);
        let mut mvhd = vec![0; 100];
        mvhd[12..16].copy_from_slice(&1000_u32.to_be_bytes());
        mvhd[16..20].copy_from_slice(&2500_u32.to_be_bytes());
        let moov = atom(
            b"moov",
            &[&atom(b"mvhd", &[&mvhd]), &atom(b"udta", &[&meta])],
        );
        let file = [
            atom(b"ftyp", &[b"M4A \0\0\0\0"]),
            atom(b"mdat", &[&[0; 9]]),
            moov,
        ]
        .concat();
        assert_eq!(read(&file), opening(Duration::from_millis(2500)));
    }

    #[test]
    fn broken_and_other_files_have_no_tags() {
        for data in [
            &b""[..],
            b"ID3",
            b"ID3\x04\0\0\x7F\x7F\x7F\x7FTIT2",
            b"fLaC\x84\xFF\xFF\xFF",
            b"OggS",
            b"RIFF\0\0\0\0WAVELIST\x04\0\0\0INFO",
            b"\0\0\0\x08ftyp\0\0\0\x01moov",
            b"this is a text and no song at all",
        ] {
            assert_eq!(read(data), Tags::default(), "{data:?}");
        }
    }
}
