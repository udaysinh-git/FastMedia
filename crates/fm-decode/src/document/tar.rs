//! TAR has no directory, so all headers are read, and the data between them is not.

use fm_core::DecodeError;

use super::file::File;
use super::{MAX_MEMBERS, Member, Members};
use crate::rows::cut_off;

const BLOCK: u64 = 512;
/// A name that is longer than the header has room for.
const MAX_NAME: u64 = 64 << 10;

pub struct Tar {
    members: Vec<Member>,
    offsets: Vec<u64>,
}

impl Tar {
    pub fn open(file: &File) -> Result<Self, DecodeError> {
        let len = file.len()?;
        let mut tar = Self {
            members: Vec::new(),
            offsets: Vec::new(),
        };
        let mut at = 0_u64;
        let (mut long_name, mut long_size) = (None, None);
        while at.saturating_add(BLOCK) <= len && tar.members.len() < MAX_MEMBERS {
            let header = file.part(at, BLOCK)?;
            if !has_sum(&header) {
                // The archive ends with empty blocks.
                break;
            }
            let own_size = number(&header[124..136]).ok_or_else(cut_off)?;
            let data = at + BLOCK;
            let kind = header[156];
            let size = match kind {
                b'L' | b'x' | b'g' => own_size,
                _ => long_size.take().unwrap_or(own_size),
            };
            match kind {
                b'L' if size <= MAX_NAME => long_name = Some(text(&file.part(data, size)?)),
                b'x' if size <= MAX_NAME => {
                    for (key, value) in records(&file.part(data, size)?) {
                        match key {
                            b"path" => long_name = Some(text(value)),
                            b"size" => long_size = text(value).parse().ok(),
                            _ => {}
                        }
                    }
                }
                b'g' => {}
                _ => {
                    let is_file = matches!(kind, 0 | b'0' | b'7');
                    tar.members.push(Member {
                        name: long_name.take().unwrap_or_else(|| short_name(&header)),
                        size: if is_file { size } else { 0 },
                        locked: false,
                    });
                    tar.offsets.push(data);
                }
            }
            let blocks = size.div_ceil(BLOCK);
            let next = blocks.checked_mul(BLOCK).and_then(|n| n.checked_add(data));
            at = next.ok_or_else(cut_off)?;
        }
        Ok(tar)
    }
}

/// The sum over the header, with its own field as spaces.
fn has_sum(header: &[u8]) -> bool {
    let sum: u64 = (0..)
        .zip(header)
        .map(|(at, byte)| match at {
            148..156 => 32,
            _ => u64::from(*byte),
        })
        .sum();
    header[0] != 0 && number(&header[148..156]) == Some(sum)
}

/// Octal digits, or a binary number behind a set bit.
fn number(field: &[u8]) -> Option<u64> {
    if field[0] & 0x80 != 0 {
        let (high, low) = field.split_at(field.len() - 8);
        let is_small = high[0] == 0x80 && high[1..].iter().all(|b| *b == 0);
        return is_small
            .then(|| low.first_chunk().map(|low| u64::from_be_bytes(*low)))
            .flatten();
    }
    let digits = text(field);
    match digits.trim() {
        "" => Some(0),
        digits => u64::from_str_radix(digits, 8).ok(),
    }
}

/// Up to the first zero.
fn text(field: &[u8]) -> String {
    let end = field.iter().position(|b| *b == 0).unwrap_or(field.len());
    String::from_utf8_lossy(&field[..end]).into_owned()
}

fn short_name(header: &[u8]) -> String {
    let name = text(&header[..100]);
    let prefix = text(&header[345..500]);
    // GNU keeps other things in that place.
    if &header[257..263] != b"ustar\0" || prefix.is_empty() {
        return name;
    }
    format!("{prefix}/{name}")
}

/// Lines of `length key=value`.
fn records(bytes: &[u8]) -> Vec<(&[u8], &[u8])> {
    let mut found = Vec::new();
    let mut rest = bytes;
    while let Some(space) = rest.iter().position(|b| *b == b' ') {
        let length = text(&rest[..space]).parse::<usize>().unwrap_or(0);
        let Some(line) = rest.get(space + 1..length) else {
            break;
        };
        let line = line.strip_suffix(b"\n").unwrap_or(line);
        if let Some(equals) = line.iter().position(|b| *b == b'=') {
            found.push((&line[..equals], &line[equals + 1..]));
        }
        rest = &rest[length..];
    }
    found
}

impl Members for Tar {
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
        let (Some(member), Some(offset)) = (self.members.get(wanted), self.offsets.get(wanted))
        else {
            return Err(cut_off());
        };
        if member.size > most {
            return Err(DecodeError::TooLarge {
                needed: member.size,
                allowed: most,
            });
        }
        // The last picture of an archive that is cut off may still show its upper part.
        let rest = file.len()?.saturating_sub(*offset);
        take(wanted, file.part(*offset, member.size.min(rest))?);
        Ok(())
    }
}
