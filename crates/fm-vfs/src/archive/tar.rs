//! TAR files have a header before each file and no directory, so all headers are read once.

use fm_core::{ByteSource, Cancel, VfsError, VfsErrorKind};

use super::{MOST, Member, Packing, damaged, read, tidy};

const BLOCK: u64 = 512;
/// Of a long name or a list of further facts.
const LONGEST: u64 = 1 << 20;

pub(super) fn is_one(file: &dyn ByteSource, len: u64, cancel: &Cancel) -> Result<bool, VfsError> {
    let mut header = [0; BLOCK as usize];
    if len < BLOCK {
        return Ok(false);
    }
    read(file, 0, &mut header, cancel)?;
    Ok(is_header(&header))
}

/// The sum of its bytes, with spaces for the sum itself.
fn is_header(header: &[u8; BLOCK as usize]) -> bool {
    let sum: u64 = header
        .iter()
        .enumerate()
        .map(|(at, byte)| {
            if (148..156).contains(&at) {
                32
            } else {
                u64::from(*byte)
            }
        })
        .sum();
    number(&header[148..156]) == Some(sum)
}

/// Digits of base 8, or a large number in bytes.
fn number(field: &[u8]) -> Option<u64> {
    if field.first()? & 0x80 != 0 {
        let high = u64::from(field[0] & 0x7f);
        return field[1..].iter().try_fold(high, |number, byte| {
            number
                .checked_mul(256)
                .map(|number| number | u64::from(*byte))
        });
    }
    let text = std::str::from_utf8(field).ok()?;
    let text = text.trim_matches([' ', '\0']);
    if text.is_empty() {
        return Some(0);
    }
    u64::from_str_radix(text, 8).ok()
}

fn text(field: &[u8]) -> String {
    let end = field.iter().position(|byte| *byte == 0);
    String::from_utf8_lossy(&field[..end.unwrap_or(field.len())]).into_owned()
}

/// `12 path=a/b\n` and so on.
fn facts(mut bytes: &[u8]) -> Vec<(String, String)> {
    let mut all = Vec::new();
    while let Some(space) = bytes.iter().position(|byte| *byte == b' ') {
        let len = std::str::from_utf8(&bytes[..space]).ok();
        let Some(len) = len.and_then(|len| len.parse::<usize>().ok()) else {
            break;
        };
        let Some(fact) = bytes.get(space + 1..len) else {
            break;
        };
        let fact = String::from_utf8_lossy(fact);
        if let Some((name, value)) = fact.trim_end_matches('\n').split_once('=') {
            all.push((name.to_owned(), value.to_owned()));
        }
        bytes = &bytes[len..];
    }
    all
}

pub(super) fn members(
    file: &dyn ByteSource,
    len: u64,
    cancel: &Cancel,
) -> Result<Vec<Member>, VfsError> {
    let mut members = Vec::new();
    let mut at = 0;
    let (mut long, mut further) = (None, Vec::new());
    // Two empty blocks are the end, and some programs forget them.
    while at + BLOCK <= len {
        if cancel.is_cancelled() {
            return Err(VfsErrorKind::Cancelled.into());
        }
        let mut header = [0; BLOCK as usize];
        read(file, at, &mut header, cancel)?;
        if header.iter().all(|byte| *byte == 0) {
            break;
        }
        if !is_header(&header) {
            return Err(damaged());
        }
        let data = at + BLOCK;
        let mut size = number(&header[124..136]).ok_or_else(damaged)?;
        let kind = header[156];
        if matches!(kind, b'L' | b'x') {
            if size > LONGEST {
                return Err(damaged());
            }
            let mut bytes = vec![0; size as usize];
            read(file, data, &mut bytes, cancel)?;
            if kind == b'L' {
                long = Some(text(&bytes));
            } else {
                further = facts(&bytes);
            }
            at = data + size.next_multiple_of(BLOCK);
            continue;
        }
        let mut name = text(&header[..100]);
        if &header[257..262] == b"ustar" && header[345] != 0 && header[262] == 0 {
            name = format!("{}/{name}", text(&header[345..500]));
        }
        name = long.take().unwrap_or(name);
        let mut seconds = number(&header[136..148]).and_then(|time| i64::try_from(time).ok());
        for (key, value) in std::mem::take(&mut further) {
            match &*key {
                "path" => name = value,
                "size" => size = value.parse().map_err(|_| damaged())?,
                "mtime" => {
                    let whole = value.split('.').next().unwrap_or_default();
                    seconds = whole.parse().ok().or(seconds);
                }
                _ => {}
            }
        }
        let is_folder = kind == b'5' || name.ends_with('/');
        // Links and devices have nothing to show.
        if matches!(kind, 0 | b'0' | b'7' | b'5')
            && let Some(name) = tidy(&name)
        {
            members.push(Member {
                name,
                is_folder,
                offset: data,
                packed: size,
                size,
                crc: None,
                packing: Packing::Stored,
                seconds,
            });
        }
        if members.len() > MOST {
            return Err(damaged());
        }
        let size = if matches!(kind, b'1' | b'2') { 0 } else { size };
        let end = size.checked_next_multiple_of(BLOCK);
        at = end
            .and_then(|end| data.checked_add(end))
            .ok_or_else(damaged)?;
    }
    Ok(members)
}
