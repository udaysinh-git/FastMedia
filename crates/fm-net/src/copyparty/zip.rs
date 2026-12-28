//! Reads a ZIP file while it arrives. Only what copyparty writes: entries without compression,
//! with their true size in front.

use bytes::{Buf, Bytes, BytesMut};
use fm_core::{VfsError, VfsErrorKind};

const ENTRY: [u8; 4] = *b"PK\x03\x04";
const HEADER: usize = 30;
/// Signature, checksum and two sizes behind the data.
const DESCRIPTOR: usize = 16;
/// The checksum was not known when the header was written.
const HAS_DESCRIPTOR: u16 = 1 << 3;

pub(super) enum Part {
    /// Needs more bytes.
    More,
    Entry(String, Bytes),
    /// The directory has begun, which repeats what is known.
    End,
}

pub(super) struct Entries {
    bytes: BytesMut,
    most: usize,
}

impl Entries {
    /// An entry of more than `most` bytes is an error.
    pub fn new(most: usize) -> Self {
        Self {
            bytes: BytesMut::new(),
            most,
        }
    }

    pub fn add(&mut self, bytes: &[u8]) {
        self.bytes.extend_from_slice(bytes);
    }

    pub fn next(&mut self) -> Result<Part, VfsError> {
        let Some(signature) = self.bytes.first_chunk::<4>() else {
            return Ok(Part::More);
        };
        if *signature != ENTRY {
            return if signature.starts_with(b"PK") {
                Ok(Part::End)
            } else {
                Err(VfsErrorKind::Protocol.into())
            };
        }
        let Some(header) = self.bytes.first_chunk::<HEADER>() else {
            return Ok(Part::More);
        };
        let short = |at: usize| u16::from_le_bytes([header[at], header[at + 1]]);
        let long = |at: usize| u32::from(short(at)) | u32::from(short(at + 2)) << 16;
        let (flags, method, size) = (short(6), short(8), long(18) as usize);
        let (name, extra) = (usize::from(short(26)), usize::from(short(28)));
        if method != 0 || long(22) as usize != size {
            return Err(VfsErrorKind::Protocol.into());
        }
        if size > self.most {
            return Err(VfsErrorKind::TooLarge.into());
        }
        let descriptor = if flags & HAS_DESCRIPTOR != 0 {
            DESCRIPTOR
        } else {
            0
        };
        let before = HEADER + name + extra;
        if self.bytes.len() < before + size + descriptor {
            return Ok(Part::More);
        }
        let mut entry = self.bytes.split_to(before + size + descriptor).freeze();
        entry.advance(HEADER);
        let name = String::from_utf8_lossy(&entry.split_to(name)).into_owned();
        entry.advance(extra);
        entry.truncate(size);
        Ok(Part::Entry(name, entry))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, data: &[u8]) -> Vec<u8> {
        let mut bytes = b"PK\x03\x04\x0a\x00\x08\x08\x00\x00".to_vec();
        bytes.extend([0; 8]);
        for _ in 0..2 {
            bytes.extend((data.len() as u32).to_le_bytes());
        }
        bytes.extend((name.len() as u16).to_le_bytes());
        bytes.extend(16_u16.to_le_bytes());
        bytes.extend(name.as_bytes());
        bytes.extend([0; 16]);
        bytes.extend(data);
        bytes.extend(b"PK\x07\x08");
        bytes.extend([0; 12]);
        bytes
    }

    #[test]
    fn entries_are_read_from_pieces_of_any_size() {
        let mut file = [entry("ü.webp", b"first"), entry("b.webp", b"")].concat();
        file.extend(b"PK\x01\x02 and so on");
        for piece in [1, 7, 1_000] {
            let mut entries = Entries::new(5);
            let mut pieces = file.chunks(piece);
            let mut found = Vec::new();
            loop {
                match entries.next().unwrap() {
                    Part::More => entries.add(pieces.next().unwrap()),
                    Part::Entry(name, bytes) => found.push((name, bytes)),
                    Part::End => break,
                }
            }
            assert_eq!(found[0], ("ü.webp".into(), Bytes::from_static(b"first")));
            assert_eq!(found[1], ("b.webp".into(), Bytes::new()));
            assert_eq!(found.len(), 2);
        }
    }

    #[test]
    fn a_file_that_comes_whole_is_refused_before_it_is_read() {
        let mut entries = Entries::new(100);
        entries.add(&entry("film.mp4", &[0; 101])[..40]);
        let error = entries.next().err().unwrap();
        assert_eq!(error.kind, VfsErrorKind::TooLarge);
        let mut entries = Entries::new(100);
        entries.add(b"<html>");
        assert!(entries.next().is_err());
    }
}
