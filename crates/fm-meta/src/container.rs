//! Finds the EXIF block of a file. Only headers are read, the rest is jumped over.

use std::io::{self, Read, Seek, SeekFrom};

use crate::{Exif, boxes};

/// More than any program writes. A length above it is damage.
pub(crate) const MOST: u64 = 4 << 20;
/// Segments and chunks before a file counts as damaged.
pub(crate) const MOST_PARTS: usize = 10_000;

/// The EXIF data of a JPEG, PNG, WebP, TIFF, HEIC, AVIF or JPEG XL file. `None` when it has none or is of another kind.
pub fn read_exif(file: &mut (impl Read + Seek)) -> io::Result<Option<Exif>> {
    Ok(exif_block(file)?.and_then(|block| Exif::parse(&block)))
}

/// The TIFF structure as the file has it. A file that ends too early has none.
pub fn exif_block(file: &mut (impl Read + Seek)) -> io::Result<Option<Vec<u8>>> {
    match find(file) {
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(None),
        found => found,
    }
}

fn find(file: &mut (impl Read + Seek)) -> io::Result<Option<Vec<u8>>> {
    file.rewind()?;
    let head: [u8; 12] = bytes(file)?;
    match head {
        [0xFF, 0xD8, ..] => {
            file.seek(SeekFrom::Start(2))?;
            jpeg(file)
        }
        [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1A, b'\n', ..] => {
            file.seek(SeekFrom::Start(8))?;
            png(file)
        }
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P'] => webp(file),
        // Raw files of many cameras begin like this too. Their entries come early.
        [b'I', b'I', 42, 0, ..] | [b'M', b'M', 0, 42, ..] => {
            file.rewind()?;
            part(file, MOST).map(Some)
        }
        [_, _, _, _, b'f', b't', b'y', b'p', ..] => boxes::heif(file),
        [0, 0, 0, 12, b'J', b'X', b'L', b' ', ..] => boxes::jpeg_xl(file),
        _ => Ok(None),
    }
}

pub(crate) fn bytes<const N: usize>(file: &mut impl Read) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    file.read_exact(&mut bytes)?;
    Ok(bytes)
}

/// The next `len` bytes, or fewer at the end of the file.
pub(crate) fn part(file: &mut impl Read, len: u64) -> io::Result<Vec<u8>> {
    let mut part = Vec::new();
    file.take(len.min(MOST)).read_to_end(&mut part)?;
    Ok(part)
}

pub(crate) fn skip(file: &mut impl Seek, len: u64) -> io::Result<()> {
    let len = i64::try_from(len).map_err(|_| io::ErrorKind::UnexpectedEof)?;
    file.seek_relative(len)
}

fn jpeg(file: &mut (impl Read + Seek)) -> io::Result<Option<Vec<u8>>> {
    for _ in 0..MOST_PARTS {
        let [mark, mut kind] = bytes(file)?;
        if mark != 0xFF {
            return Ok(None);
        }
        // Any number of them may fill the space before a segment.
        while kind == 0xFF {
            [kind] = bytes(file)?;
        }
        match kind {
            // The pixels, or the end.
            0xDA | 0xD9 => return Ok(None),
            0x01 | 0xD0..=0xD7 => continue,
            _ => {}
        }
        let len = u64::from(u16::from_be_bytes(bytes(file)?)).saturating_sub(2);
        if kind != 0xE1 {
            skip(file, len)?;
            continue;
        }
        let block = part(file, len)?;
        // The same segment also holds XMP.
        if let Some(block) = block.strip_prefix(b"Exif\0\0") {
            return Ok(Some(block.to_vec()));
        }
    }
    Ok(None)
}

fn png(file: &mut (impl Read + Seek)) -> io::Result<Option<Vec<u8>>> {
    for _ in 0..MOST_PARTS {
        let len = u64::from(u32::from_be_bytes(bytes(file)?));
        match &bytes(file)? {
            b"eXIf" => return part(file, len).map(Some),
            b"IEND" => return Ok(None),
            // The check sum stands behind the data.
            _ => skip(file, len + 4)?,
        }
    }
    Ok(None)
}

fn webp(file: &mut (impl Read + Seek)) -> io::Result<Option<Vec<u8>>> {
    for _ in 0..MOST_PARTS {
        let kind: [u8; 4] = bytes(file)?;
        let len = u64::from(u32::from_le_bytes(bytes(file)?));
        if &kind == b"EXIF" {
            return part(file, len).map(Some);
        }
        skip(file, len + len % 2)?;
    }
    Ok(None)
}
