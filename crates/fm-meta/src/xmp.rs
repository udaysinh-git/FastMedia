//! Finds the XMP packet of a file, and single values in it. The packet is XML, of which we need a
//! few plain values only, so there is no parser.

use std::io::{self, ErrorKind, Read, Seek, SeekFrom};

use crate::boxes;
use crate::container::{MOST_PARTS, bytes, part, skip};

const JPEG_NAME: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
const PNG_NAME: &[u8] = b"XML:com.adobe.xmp\0";
/// The entry of a TIFF file with the packet.
const TIFF_TAG: u16 = 700;

/// The packet of a JPEG, PNG, WebP, TIFF, HEIC, AVIF or JPEG XL file. `None` when it has none or is
/// of another kind.
pub fn xmp_packet(file: &mut (impl Read + Seek)) -> io::Result<Option<Vec<u8>>> {
    match find(file) {
        Err(error) if error.kind() == ErrorKind::UnexpectedEof => Ok(None),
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
        [b'I', b'I', 42, 0, ..] => tiff(file, false),
        [b'M', b'M', 0, 42, ..] => tiff(file, true),
        [_, _, _, _, b'f', b't', b'y', b'p', ..] => boxes::heif_xmp(file),
        [0, 0, 0, 12, b'J', b'X', b'L', b' ', ..] => boxes::jpeg_xl_xmp(file),
        _ => Ok(None),
    }
}

/// The contents of the first segment of a kind that begins with `name`, without the name.
pub(crate) fn jpeg_segment(
    file: &mut (impl Read + Seek),
    wanted: u8,
    name: &[u8],
) -> io::Result<Option<Vec<u8>>> {
    for _ in 0..MOST_PARTS {
        let [mark, mut kind] = bytes(file)?;
        if mark != 0xFF {
            return Ok(None);
        }
        while kind == 0xFF {
            [kind] = bytes(file)?;
        }
        match kind {
            0xDA | 0xD9 => return Ok(None),
            0x01 | 0xD0..=0xD7 => continue,
            _ => {}
        }
        let len = u64::from(u16::from_be_bytes(bytes(file)?)).saturating_sub(2);
        if kind != wanted {
            skip(file, len)?;
            continue;
        }
        let block = part(file, len)?;
        if let Some(rest) = block.strip_prefix(name) {
            return Ok(Some(rest.to_vec()));
        }
    }
    Ok(None)
}

fn jpeg(file: &mut (impl Read + Seek)) -> io::Result<Option<Vec<u8>>> {
    jpeg_segment(file, 0xE1, JPEG_NAME)
}

fn png(file: &mut (impl Read + Seek)) -> io::Result<Option<Vec<u8>>> {
    for _ in 0..MOST_PARTS {
        let len = u64::from(u32::from_be_bytes(bytes(file)?));
        match &bytes(file)? {
            b"iTXt" => {
                let block = part(file, len)?;
                skip(file, 4)?;
                let Some(rest) = block.strip_prefix(PNG_NAME) else {
                    continue;
                };
                // A packet is never compressed, and has no language.
                let [0, _, rest @ ..] = rest else { continue };
                let mut texts = rest.splitn(3, |byte| *byte == 0);
                if let Some(packet) = texts.nth(2) {
                    return Ok(Some(packet.to_vec()));
                }
            }
            b"IEND" => return Ok(None),
            _ => skip(file, len + 4)?,
        }
    }
    Ok(None)
}

fn webp(file: &mut (impl Read + Seek)) -> io::Result<Option<Vec<u8>>> {
    for _ in 0..MOST_PARTS {
        let kind: [u8; 4] = bytes(file)?;
        let len = u64::from(u32::from_le_bytes(bytes(file)?));
        if &kind == b"XMP " {
            return part(file, len).map(Some);
        }
        skip(file, len + len % 2)?;
    }
    Ok(None)
}

fn tiff(file: &mut (impl Read + Seek), big: bool) -> io::Result<Option<Vec<u8>>> {
    let short = |bytes: [u8; 2]| {
        if big {
            u16::from_be_bytes(bytes)
        } else {
            u16::from_le_bytes(bytes)
        }
    };
    let long = |bytes: [u8; 4]| {
        if big {
            u32::from_be_bytes(bytes)
        } else {
            u32::from_le_bytes(bytes)
        }
    };
    file.seek(SeekFrom::Start(4))?;
    let first = long(bytes(file)?);
    file.seek(SeekFrom::Start(first.into()))?;
    for _ in 0..short(bytes(file)?) {
        let [a, b, _, _, c, d, e, f, g, h, i, j]: [u8; 12] = bytes(file)?;
        if short([a, b]) != TIFF_TAG {
            continue;
        }
        let (len, at) = (long([c, d, e, f]), long([g, h, i, j]));
        file.seek(SeekFrom::Start(at.into()))?;
        return part(file, len.into()).map(Some);
    }
    Ok(None)
}

/// The first value of a property such as `GPano:ProjectionType`, which is written as an attribute
/// or as an element.
pub fn property<'a>(packet: &'a [u8], name: &str) -> Option<&'a str> {
    let mut rest = packet;
    loop {
        let at = rest
            .windows(name.len())
            .position(|part| part == name.as_bytes())?;
        rest = rest.get(at + name.len()..)?;
        if let Some(value) = value(rest) {
            return Some(value);
        }
    }
}

fn value(after_name: &[u8]) -> Option<&str> {
    let is_space = u8::is_ascii_whitespace;
    let (value, end) = match after_name.trim_ascii_start() {
        [b'=', rest @ ..] => match rest.trim_ascii_start() {
            [quote @ (b'"' | b'\''), rest @ ..] => (rest, *quote),
            _ => return None,
        },
        // An element, which may have attributes.
        [b'>', rest @ ..] => (rest, b'<'),
        _ if after_name.first().is_some_and(is_space) => {
            let close = after_name.iter().position(|byte| *byte == b'>')?;
            if after_name[..close].ends_with(b"/") {
                return None;
            }
            (after_name.get(close + 1..)?, b'<')
        }
        _ => return None,
    };
    let len = value.iter().position(|byte| *byte == end)?;
    let text = std::str::from_utf8(value.get(..len)?).ok()?.trim();
    (!text.is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    fn found(file: Vec<u8>) -> Option<Vec<u8>> {
        xmp_packet(&mut Cursor::new(file)).unwrap()
    }

    #[test]
    fn a_packet_is_found_in_each_container() {
        let packet = b"<x:xmpmeta/>";
        let exif = [0xFF, 0xE1, 0, 8, b'E', b'x', b'i', b'f', 0, 0];
        let len = (2 + JPEG_NAME.len() + packet.len()) as u16;
        let jpeg = [
            &[0xFF, 0xD8][..],
            &exif,
            &[0xFF, 0xE1],
            &len.to_be_bytes(),
            JPEG_NAME,
            packet,
            &[0xFF, 0xD9, 0, 0],
        ]
        .concat();
        assert_eq!(found(jpeg).as_deref(), Some(&packet[..]));

        let text = [PNG_NAME, &[0, 0, 0, 0], packet].concat();
        let len = (text.len() as u32).to_be_bytes();
        let png = [&b"\x89PNG\r\n\x1a\n"[..], &len, b"iTXt", &text, &[0; 4]].concat();
        assert_eq!(found(png).as_deref(), Some(&packet[..]));

        let len = (packet.len() as u32).to_le_bytes();
        let webp = [&b"RIFF\0\0\0\0WEBPXMP "[..], &len, packet].concat();
        assert_eq!(found(webp).as_deref(), Some(&packet[..]));

        let entry = [&[0x02, 0xBC, 0, 1][..], &[0, 0, 0, 12], &[0, 0, 0, 26]].concat();
        let tiff = [&b"MM\0\x2a\0\0\0\x08\0\x01"[..], &entry, &[0; 4], packet].concat();
        assert_eq!(found(tiff).as_deref(), Some(&packet[..]));

        assert_eq!(found(b"\xFF\xD8\xFF\xE1".to_vec()), None, "cut off");
    }

    #[test]
    fn values_are_attributes_or_elements() {
        let packet = br#"<a xmlns:GPano="x" GPano:Attribute = "one"
            GPano:Empty=""><GPano:Element> two </GPano:Element>
            <GPano:With rdf:type='a'>three</GPano:With></a>"#;
        assert_eq!(property(packet, "GPano:Attribute"), Some("one"));
        assert_eq!(property(packet, "GPano:Element"), Some("two"));
        assert_eq!(property(packet, "GPano:With"), Some("three"));
        assert_eq!(property(packet, "GPano:Empty"), None);
        assert_eq!(property(packet, "GPano:Missing"), None);
    }
}
