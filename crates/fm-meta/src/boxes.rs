//! Finds the EXIF block in files made of boxes: HEIC and AVIF, where a table says at which place of
//! the file it is, and JPEG XL, where it has a box of its own.

use std::io::{self, ErrorKind, Read, Seek, SeekFrom};

use crate::container::{MOST, MOST_PARTS, bytes, part, skip};

/// A box starts here. Returns its kind and the length of its contents, `None` for one that goes on
/// to the end of the file.
pub(crate) fn header(file: &mut impl Read) -> io::Result<([u8; 4], Option<u64>)> {
    let len = u32::from_be_bytes(bytes(file)?);
    let kind = bytes(file)?;
    let (len, header) = match len {
        0 => return Ok((kind, None)),
        1 => (u64::from_be_bytes(bytes(file)?), 16),
        len => (u64::from(len), 8),
    };
    let len = len.checked_sub(header).ok_or(ErrorKind::UnexpectedEof)?;
    Ok((kind, Some(len)))
}

/// The contents of the first box of a kind.
fn find(file: &mut (impl Read + Seek), wanted: &[u8; 4]) -> io::Result<Option<Vec<u8>>> {
    for _ in 0..MOST_PARTS {
        let (kind, len) = header(file)?;
        if kind == *wanted {
            return part(file, len.unwrap_or(MOST)).map(Some);
        }
        match len {
            Some(len) => skip(file, len)?,
            None => return Ok(None),
        }
    }
    Ok(None)
}

/// The block begins with the distance to the TIFF structure.
fn without_distance(block: &[u8]) -> Option<Vec<u8>> {
    let mut rest = block;
    let distance = usize::try_from(number(&mut rest, 4)?).ok()?;
    rest.get(distance..).map(<[u8]>::to_vec)
}

pub fn jpeg_xl(file: &mut (impl Read + Seek)) -> io::Result<Option<Vec<u8>>> {
    file.rewind()?;
    Ok(find(file, b"Exif")?.and_then(|block| without_distance(&block)))
}

/// The box `xml ` has the XMP packet as it is.
pub fn jpeg_xl_xmp(file: &mut (impl Read + Seek)) -> io::Result<Option<Vec<u8>>> {
    file.rewind()?;
    find(file, b"xml ")
}

pub fn heif(file: &mut (impl Read + Seek)) -> io::Result<Option<Vec<u8>>> {
    let block = item(file, |info| info.starts_with(b"Exif"))?;
    Ok(block.and_then(|block| without_distance(&block)))
}

/// The XMP packet of a HEIC or AVIF file.
pub fn heif_xmp(file: &mut (impl Read + Seek)) -> io::Result<Option<Vec<u8>>> {
    const KIND: &[u8] = b"application/rdf+xml";
    item(file, |info| {
        info.starts_with(b"mime") && info.windows(KIND.len()).any(|part| part == KIND)
    })
}

/// The first item whose kind and names pass `wanted`.
fn item(
    file: &mut (impl Read + Seek),
    wanted: impl Fn(&[u8]) -> bool,
) -> io::Result<Option<Vec<u8>>> {
    file.rewind()?;
    let Some(meta) = find(file, b"meta")? else {
        return Ok(None);
    };
    let Some(place) = place(&meta, wanted) else {
        return Ok(None);
    };
    match place {
        Place::File { start, len } => {
            file.seek(SeekFrom::Start(start))?;
            part(file, len).map(Some)
        }
        Place::Here(block) => Ok(Some(block)),
    }
}

enum Place {
    File { start: u64, len: u64 },
    Here(Vec<u8>),
}

/// Takes a number of up to 8 bytes off the front.
pub(crate) fn number(rest: &mut &[u8], size: usize) -> Option<u64> {
    let (number, left) = rest.split_at_checked(size)?;
    *rest = left;
    Some(
        number
            .iter()
            .fold(0, |all, byte| all << 8 | u64::from(*byte)),
    )
}

/// Takes the next box off the front.
pub(crate) fn next<'a>(rest: &mut &'a [u8]) -> Option<([u8; 4], &'a [u8])> {
    let (kind, len) = header(rest).ok()?;
    let len = len.map_or(Some(rest.len()), |len| usize::try_from(len).ok())?;
    let (contents, left) = rest.split_at_checked(len)?;
    *rest = left;
    Some((kind, contents))
}

/// Where an item is, from the contents of the `meta` box.
fn place(meta: &[u8], wanted: impl Fn(&[u8]) -> bool) -> Option<Place> {
    // Its version and flags.
    let mut rest = meta.get(4..)?;
    let (mut infos, mut places, mut data) = (None, None, None);
    while let Some((kind, contents)) = next(&mut rest) {
        match &kind {
            b"iinf" => infos = Some(contents),
            b"iloc" => places = Some(contents),
            b"idat" => data = Some(contents),
            _ => {}
        }
    }
    let item = number_of(infos?, wanted)?;
    let (is_here, start, len) = location(places?, item)?;
    if !is_here {
        return Some(Place::File { start, len });
    }
    let start = usize::try_from(start).ok()?;
    let end = start.checked_add(usize::try_from(len).ok()?)?;
    Some(Place::Here(data?.get(start..end)?.to_vec()))
}

/// The number of the first item that is wanted.
fn number_of(mut infos: &[u8], wanted: impl Fn(&[u8]) -> bool) -> Option<u64> {
    let version = number(&mut infos, 4)? >> 24;
    number(&mut infos, if version == 0 { 2 } else { 4 })?;
    while let Some((kind, mut info)) = next(&mut infos) {
        let version = number(&mut info, 4)? >> 24;
        if &kind != b"infe" || version < 2 {
            continue;
        }
        let item = number(&mut info, if version == 2 { 2 } else { 4 })?;
        let _protection = number(&mut info, 2)?;
        if wanted(info) {
            return Some(item);
        }
    }
    None
}

/// Whether an item is in the `meta` box itself, its start and its length.
fn location(mut places: &[u8], wanted: u64) -> Option<(bool, u64, u64)> {
    let rest = &mut places;
    let version = number(rest, 4)? >> 24;
    let sizes = number(rest, 2)?;
    let size = |shift: u32| (sizes >> shift & 15) as usize;
    let [of_offset, of_length, of_base, of_index] = [12, 8, 4, 0].map(size);
    if [of_offset, of_length, of_base, of_index]
        .iter()
        .any(|size| *size > 8)
    {
        return None;
    }
    let long = if version < 2 { 2 } else { 4 };
    let has_method = version == 1 || version == 2;
    let of_index = if has_method { of_index } else { 0 };
    for _ in 0..number(rest, long)? {
        let item = number(rest, long)?;
        let method = if has_method { number(rest, 2)? & 15 } else { 0 };
        let _file = number(rest, 2)?;
        let base = number(rest, of_base)?;
        let count = number(rest, 2)?;
        for index in 0..count {
            let _index = number(rest, of_index)?;
            let start = number(rest, of_offset)?;
            let len = number(rest, of_length)?;
            // No program writes such a small block in several parts.
            if index == 0 && item == wanted && count == 1 && method < 2 {
                return Some((method == 1, base.checked_add(start)?, len));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use crate::exif_block;

    const TIFF: &[u8] = b"MM\0\x2a\0\0\0\x08\0\0";

    fn one(kind: &[u8; 4], contents: &[&[u8]]) -> Vec<u8> {
        let contents = contents.concat();
        let len = contents.len() as u32 + 8;
        [&len.to_be_bytes()[..], kind, &contents].concat()
    }

    /// An `iloc` of version 1 with one item, number 2.
    fn places(method: u8, start: u32, len: u32) -> Vec<u8> {
        let head = [1, 0, 0, 0, 0x44, 0, 0, 1, 0, 2, 0, method, 0, 0, 0, 1];
        one(b"iloc", &[&head, &start.to_be_bytes(), &len.to_be_bytes()])
    }

    fn heic(method: u8, start: u32, len: u32, data: &[u8]) -> Vec<u8> {
        let picture = one(b"infe", &[&[2, 0, 0, 0, 0, 1, 0, 0], b"hvc1\0"]);
        let exif = one(b"infe", &[&[2, 0, 0, 0, 0, 2, 0, 0], b"Exif\0"]);
        let infos = one(b"iinf", &[&[0, 0, 0, 0, 0, 2], &picture, &exif]);
        let places = places(method, start, len);
        let data = one(b"idat", &[data]);
        let meta = one(b"meta", &[&[0; 4], &infos, &places, &data]);
        [one(b"ftyp", &[b"heic\0\0\0\0"]), meta].concat()
    }

    fn found(file: Vec<u8>) -> Option<Vec<u8>> {
        exif_block(&mut Cursor::new(file)).unwrap()
    }

    #[test]
    fn a_heic_says_where_its_exif_block_is() {
        let block = [&[0, 0, 0, 6][..], b"Exif\0\0", TIFF].concat();
        let len = block.len() as u32;
        let inside = heic(1, 3, len, &[b"abc", &block[..]].concat());
        assert_eq!(found(inside).as_deref(), Some(TIFF));

        let start = heic(0, 0, len, b"").len() as u32;
        let behind = [heic(0, start, len, b""), block].concat();
        assert_eq!(found(behind).as_deref(), Some(TIFF));
        assert_eq!(found(heic(0, 1 << 30, len, b"")), None, "cut off");
        assert_eq!(found(heic(1, u32::MAX, len, b"")), None);
    }

    #[test]
    fn a_jpeg_xl_has_a_box_with_it() {
        let start = one(b"JXL ", &[b"\r\n\x87\n"]);
        let exif = one(b"Exif", &[&[0; 4], TIFF]);
        let file = [start.clone(), one(b"jxlc", &[b"pixels"]), exif].concat();
        assert_eq!(found(file).as_deref(), Some(TIFF));
        assert_eq!(found(start), None);
    }
}
