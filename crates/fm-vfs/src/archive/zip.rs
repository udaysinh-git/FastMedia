//! The directory of a ZIP file, which stands at its end.

use fm_core::{ByteSource, Cancel, VfsError, clock};

use super::{MOST, Member, Packing, damaged, read, tidy};

const END: [u8; 4] = *b"PK\x05\x06";
const END_LEN: usize = 22;
/// The end can have a comment behind it.
const COMMENT: usize = 0xffff;
const FAR: [u8; 4] = *b"PK\x06\x07";
const FAR_LEN: usize = 20;
const FAR_END: [u8; 4] = *b"PK\x06\x06";
const ENTRY: [u8; 4] = *b"PK\x01\x02";
const ENTRY_LEN: usize = 46;
const FILE: [u8; 4] = *b"PK\x03\x04";
const FILE_LEN: u64 = 30;
const LARGEST: u64 = 256 << 20;

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    let bytes = bytes.get(at..at + 2)?;
    Some(u16::from_le_bytes([bytes[0], bytes[1]]))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    let bytes = bytes.get(at..at + 4)?;
    Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn u64_at(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u64::from(u32_at(bytes, at)?) | u64::from(u32_at(bytes, at + 4)?) << 32)
}

pub(super) fn members(
    file: &dyn ByteSource,
    len: u64,
    cancel: &Cancel,
) -> Result<Vec<Member>, VfsError> {
    let tail_len = len.min((FAR_LEN + END_LEN + COMMENT) as u64);
    let tail_at = len - tail_len;
    let mut tail = vec![0; tail_len as usize];
    read(file, tail_at, &mut tail, cancel)?;
    let at = tail.windows(4).rposition(|sign| sign == END);
    let at = at.filter(|at| at + END_LEN <= tail.len());
    let at = at.ok_or_else(damaged)?;
    let (mut size, mut start) = u32_at(&tail, at + 12)
        .zip(u32_at(&tail, at + 16))
        .map(|(size, start)| (u64::from(size), u64::from(start)))
        .ok_or_else(damaged)?;
    let mut end = tail_at + at as u64;
    // Large archives have another end before this one.
    let far = at
        .checked_sub(FAR_LEN)
        .filter(|far| tail[*far..].starts_with(&FAR));
    if let Some(far) = far {
        let far = u64_at(&tail, far + 8).ok_or_else(damaged)?;
        let mut about = [0; 56];
        read(file, far, &mut about, cancel)?;
        if !about.starts_with(&FAR_END) {
            return Err(damaged());
        }
        size = u64_at(&about, 40).ok_or_else(damaged)?;
        start = u64_at(&about, 48).ok_or_else(damaged)?;
        end = far;
    }
    if size > LARGEST || size > end {
        return Err(damaged());
    }
    // Something can stand before the archive, such as a program that unpacks it. Then all offsets
    // are off by its length.
    let before = (end - size).checked_sub(start).ok_or_else(damaged)?;
    let mut bytes = vec![0; size as usize];
    read(file, end - size, &mut bytes, cancel)?;
    let mut members = Vec::new();
    let mut rest = &bytes[..];
    while rest.starts_with(&ENTRY) {
        let (member, used) = entry(rest, before).ok_or_else(damaged)?;
        rest = &rest[used..];
        members.extend(member);
        if members.len() > MOST {
            return Err(damaged());
        }
    }
    Ok(members)
}

/// One entry and its length. An entry with a bad name is left out.
fn entry(bytes: &[u8], before: u64) -> Option<(Option<Member>, usize)> {
    let short = |at| u16_at(bytes, at);
    let name_len = usize::from(short(28)?);
    let extra_len = usize::from(short(30)?);
    let len = ENTRY_LEN + name_len + extra_len + usize::from(short(32)?);
    let name = bytes.get(ENTRY_LEN..ENTRY_LEN + name_len)?;
    let mut extra = bytes.get(ENTRY_LEN + name_len..ENTRY_LEN + name_len + extra_len)?;
    bytes.get(..len)?;
    let (flags, method) = (short(8)?, short(10)?);
    let mut packed = u64::from(u32_at(bytes, 20)?);
    let mut size = u64::from(u32_at(bytes, 24)?);
    let mut offset = u64::from(u32_at(bytes, 42)?);
    let mut seconds = dos_date(short(14)?, short(12)?);
    let mut unicode = None;
    while let (Some(id), Some(len)) = (u16_at(extra, 0), u16_at(extra, 2)) {
        let Some(field) = extra.get(4..4 + usize::from(len)) else {
            break;
        };
        match id {
            // The long form of those numbers that have no room above, in this order.
            1 => {
                let mut at = 0;
                for number in [&mut size, &mut packed, &mut offset] {
                    if *number == u64::from(u32::MAX) {
                        *number = u64_at(field, at)?;
                        at += 8;
                    }
                }
            }
            // In UTC, while the other date is that of a clock nobody knows.
            0x5455 if field.first().is_some_and(|flags| flags & 1 != 0) => {
                seconds = u32_at(field, 1).map(|date| i64::from(date.cast_signed()));
            }
            0x7075 => unicode = field.get(5..),
            _ => {}
        }
        extra = &extra[4 + usize::from(len)..];
    }
    let name = match unicode.or(Some(name)).map(std::str::from_utf8) {
        Some(Ok(name)) => name.to_owned(),
        _ => name.iter().map(|byte| old_letter(*byte)).collect(),
    };
    let is_folder = name.ends_with(['/', '\\']);
    let member = tidy(&name).map(|name| Member {
        name,
        is_folder,
        offset: offset.saturating_add(before),
        packed,
        size,
        crc: u32_at(bytes, 16),
        packing: match method {
            _ if flags & 1 != 0 => Packing::Closed,
            0 if packed == size => Packing::Stored,
            8 => Packing::Deflated,
            _ => Packing::Closed,
        },
        seconds,
    });
    Some((member, len))
}

/// Of a name from the time before Unicode, which has letters of the first IBM PC.
fn old_letter(byte: u8) -> char {
    const LETTERS: &str = "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜ¢£¥₧ƒáíóúñÑªº¿⌐¬½¼¡«»░▒▓│┤╡╢╖╕╣║╗╝╜╛┐\
        └┴┬├─┼╞╟╚╔╩╦╠═╬╧╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀αßΓπΣσµτΦΘΩδ∞φε∩≡±≥≤⌠⌡÷≈°∙·√ⁿ²■\u{a0}";
    if byte < 0x80 {
        return char::from(byte);
    }
    let letter = LETTERS.chars().nth(usize::from(byte - 0x80));
    letter.unwrap_or(char::REPLACEMENT_CHARACTER)
}

fn dos_date(date: u16, time: u16) -> Option<i64> {
    let (date, time) = (i64::from(date), i64::from(time));
    let (month, day) = (date >> 5 & 15, date & 31);
    ((1..=12).contains(&month) && day > 0).then(|| {
        clock::seconds([
            1980 + (date >> 9),
            month,
            day,
            time >> 11,
            time >> 5 & 63,
            (time & 31) * 2,
        ])
    })
}

/// Where a file begins, behind a header that repeats the entry with another length.
pub(super) fn data_of(
    file: &dyn ByteSource,
    offset: u64,
    cancel: &Cancel,
) -> Result<u64, VfsError> {
    let mut header = [0; FILE_LEN as usize];
    read(file, offset, &mut header, cancel)?;
    let lens = u16_at(&header, 26).zip(u16_at(&header, 28));
    let (name, extra) = lens
        .filter(|_| header.starts_with(&FILE))
        .ok_or_else(damaged)?;
    Ok(offset + FILE_LEN + u64::from(name) + u64::from(extra))
}
