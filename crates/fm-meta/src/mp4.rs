//! What an MP4 or MOV file says about spheres and eyes, from the boxes `st3d` and `sv3d` of the
//! first track that has them, or from the older box with XML.

use std::io::{self, Read, Seek, SeekFrom};

use fm_core::{Area, Immersive, Packing, Projection};

use crate::boxes::{header, next, number};
use crate::container::{MOST_PARTS, part};
use crate::immersive::panorama;

/// The box of version 1, which holds XML.
const OLD: [u8; 16] = [
    0xFF, 0xCC, 0x82, 0x63, 0xF8, 0x55, 0x4A, 0x93, 0x88, 0x14, 0x58, 0x7A, 0x02, 0x52, 0x1F, 0xDD,
];
/// The fields of a track with pictures before its boxes.
const FIELDS: usize = 78;

pub fn immersive(file: &mut (impl Read + Seek)) -> io::Result<Option<Immersive>> {
    file.rewind()?;
    let Some(end) = enter(file, u64::MAX, b"moov")? else {
        return Ok(None);
    };
    while let Some(track) = enter(file, end, b"trak")? {
        let start = file.stream_position()?;
        if let Some(found) = new(file, track)? {
            return Ok(Some(found));
        }
        file.seek(SeekFrom::Start(start))?;
        if let Some(found) = old(file, track)? {
            return Ok(Some(found));
        }
        file.seek(SeekFrom::Start(track))?;
    }
    Ok(None)
}

/// Goes to the contents of the next box of a kind before `end`, and returns where they end.
fn enter(file: &mut (impl Read + Seek), end: u64, wanted: &[u8; 4]) -> io::Result<Option<u64>> {
    for _ in 0..MOST_PARTS {
        if file.stream_position()?.saturating_add(8) > end {
            return Ok(None);
        }
        let (kind, len) = header(file)?;
        let start = file.stream_position()?;
        let stop = len.map_or(end, |len| start.saturating_add(len).min(end));
        if kind == *wanted {
            return Ok(Some(stop));
        }
        if i64::try_from(stop).is_err() {
            return Ok(None);
        }
        file.seek(SeekFrom::Start(stop))?;
    }
    Ok(None)
}

fn new(file: &mut (impl Read + Seek), mut end: u64) -> io::Result<Option<Immersive>> {
    for kind in [b"mdia", b"minf", b"stbl", b"stsd"] {
        let Some(stop) = enter(file, end, kind)? else {
            return Ok(None);
        };
        end = stop;
    }
    let len = end.saturating_sub(file.stream_position()?);
    let block = part(file, len)?;
    // The version and the count, then the first entry.
    let entry = block.get(8..).and_then(|mut rest| next(&mut rest));
    let boxes = entry.and_then(|(_, contents)| contents.get(FIELDS..));
    Ok(boxes.and_then(described))
}

/// From the boxes of the entry that describes the pictures.
fn described(mut rest: &[u8]) -> Option<Immersive> {
    let (mut found, mut is_found) = (Immersive::default(), false);
    while let Some((kind, contents)) = next(&mut rest) {
        match &kind {
            b"st3d" => {
                let (packing, right_first) = match contents.get(4) {
                    Some(1) => (Packing::TopBottom, false),
                    Some(2) => (Packing::SideBySide, false),
                    Some(4) => (Packing::SideBySide, true),
                    _ => continue,
                };
                (found.packing, found.right_first) = (packing, right_first);
                is_found = true;
            }
            b"sv3d" => {
                let mut rest = contents;
                while let Some((kind, contents)) = next(&mut rest) {
                    if kind == *b"proj" {
                        is_found |= projection(contents, &mut found);
                    }
                }
            }
            _ => {}
        }
    }
    is_found.then_some(found)
}

fn projection(mut rest: &[u8], found: &mut Immersive) -> bool {
    let mut is_known = false;
    while let Some((kind, contents)) = next(&mut rest) {
        match &kind {
            b"prhd" => {
                // The version, then the turn, the pitch and the roll.
                let angle = |at: usize| {
                    let bytes = contents.get(at..at + 4)?.try_into().ok()?;
                    Some(i32::from_be_bytes(bytes) as f32 / 65536.0)
                };
                found.tilt = [angle(8).unwrap_or(0.0), angle(12).unwrap_or(0.0)];
            }
            b"equi" => {
                found.projection = Projection::Sphere;
                found.area = bounds(contents).unwrap_or_default();
                is_known = true;
            }
            b"cbmp" => {
                // Other numbers and borders between the faces are not in use.
                if contents.get(4..8) == Some(&[0; 4]) {
                    found.projection = Projection::Cube3x2;
                    is_known = true;
                }
            }
            _ => {}
        }
    }
    is_known
}

/// The contents of `equi`: how much is cut off at the top, the bottom, the left and the right, in
/// parts of 2^32.
pub(crate) fn bounds(contents: &[u8]) -> Option<Area> {
    let mut rest = contents.get(4..)?;
    let mut side = || Some((number(&mut rest, 4)? as f64 / 4_294_967_296.0) as f32);
    let (top, bottom, left, right) = (side()?, side()?, side()?, side()?);
    let area = Area {
        x: left,
        y: top,
        width: 1.0 - left - right,
        height: 1.0 - top - bottom,
    };
    area.checked()
}

fn old(file: &mut (impl Read + Seek), end: u64) -> io::Result<Option<Immersive>> {
    while let Some(stop) = enter(file, end, b"uuid")? {
        let len = stop.saturating_sub(file.stream_position()?);
        let block = part(file, len)?;
        if let Some(xml) = block.strip_prefix(&OLD) {
            return Ok(panorama(xml, "GSpherical"));
        }
        file.seek(SeekFrom::Start(stop))?;
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    fn make(kind: &[u8; 4], parts: &[&[u8]]) -> Vec<u8> {
        let contents = parts.concat();
        let len = (contents.len() as u32 + 8).to_be_bytes();
        [&len[..], kind, &contents].concat()
    }

    fn file(boxes: &[u8], beside: &[u8]) -> Vec<u8> {
        let entry = make(b"avc1", &[&[0; FIELDS], boxes]);
        let table = make(b"stsd", &[&[0, 0, 0, 0, 0, 0, 0, 1], &entry]);
        let media = make(b"stbl", &[&make(b"stts", &[&[0; 30]]), &table]);
        let media = make(b"mdia", &[&make(b"minf", &[&media])]);
        let sound = make(b"trak", &[&make(b"tkhd", &[&[0; 9]])]);
        let track = make(b"trak", &[&make(b"tkhd", &[&[0; 9]]), &media, beside]);
        let head = make(b"ftyp", &[b"isom\0\0\0\0"]);
        let data = make(b"mdat", &[&[7; 1000]]);
        [head, data, make(b"moov", &[&sound, &track])].concat()
    }

    fn read(file: Vec<u8>) -> Option<Immersive> {
        immersive(&mut Cursor::new(file)).unwrap()
    }

    #[test]
    fn the_boxes_of_version_two_are_read() {
        let quarter = 0x4000_0000_u32.to_be_bytes();
        let angles = [0, 5 << 16, -(2 << 16)].map(i32::to_be_bytes).concat();
        let sphere = make(
            b"proj",
            &[
                &make(b"prhd", &[&[0; 4], &angles]),
                &make(b"equi", &[&[0; 12], &quarter, &quarter]),
            ],
        );
        let boxes = [
            make(b"avcC", &[&[1; 20]]),
            make(b"st3d", &[&[0, 0, 0, 0, 2]]),
            make(b"sv3d", &[&make(b"svhd", &[b"\0\0\0\0x\0"]), &sphere]),
        ]
        .concat();
        let found = read(file(&boxes, &[])).unwrap();
        assert_eq!(found.projection, Projection::Sphere);
        assert_eq!(found.area, Area::FRONT);
        assert_eq!(found.packing, Packing::SideBySide);
        assert_eq!(found.tilt, [5.0, -2.0]);

        let faces = make(b"proj", &[&make(b"cbmp", &[&[0; 12]])]);
        let found = read(file(&make(b"sv3d", &[&faces]), &[])).unwrap();
        assert_eq!(found.projection, Projection::Cube3x2);
        let mono = make(b"st3d", &[&[0; 5]]);
        assert_eq!(read(file(&mono, &[])), None);
    }

    #[test]
    fn the_xml_of_version_one_is_read() {
        let xml = b"<rdf:SphericalVideo><GSpherical:Spherical>true</GSpherical:Spherical>\
            <GSpherical:ProjectionType>equirectangular</GSpherical:ProjectionType>\
            <GSpherical:StereoMode>top-bottom</GSpherical:StereoMode></rdf:SphericalVideo>";
        let found = read(file(&[], &make(b"uuid", &[&OLD, xml]))).unwrap();
        assert_eq!(found.projection, Projection::Sphere);
        assert_eq!(found.packing, Packing::TopBottom);
    }

    #[test]
    fn damage_ends_the_search() {
        let whole = file(&make(b"st3d", &[&[0, 0, 0, 0, 1]]), &[]);
        assert!(read(whole.clone()).is_some());
        for len in 12..whole.len() {
            // An error or nothing, and no panic.
            let _ = immersive(&mut Cursor::new(&whole[..len]));
        }
    }
}
