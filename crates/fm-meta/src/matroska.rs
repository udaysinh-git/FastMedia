//! What a Matroska or WebM file says about spheres and eyes, from the description of its first
//! track with pictures that has any.

use std::io::{self, ErrorKind, Read, Seek, SeekFrom};

use fm_core::{Immersive, Packing, Projection};

use crate::container::{MOST_PARTS, bytes, part, skip};
use crate::mp4::bounds;

const SEGMENT: u32 = 0x1853_8067;
const TRACKS: u32 = 0x1654_AE6B;
/// The pictures and sounds. No file has its tracks behind them.
const CLUSTER: u32 = 0x1F43_B675;
const TRACK: u32 = 0xAE;
const VIDEO: u32 = 0xE0;
const STEREO: u32 = 0x53B8;
const PROJECTION: u32 = 0x7670;
const KIND: u32 = 0x7671;
const PRIVATE: u32 = 0x7672;
const PITCH: u32 = 0x7674;
const ROLL: u32 = 0x7675;

pub fn immersive(file: &mut (impl Read + Seek)) -> io::Result<Option<Immersive>> {
    file.seek(SeekFrom::Start(0))?;
    for _ in 0..MOST_PARTS {
        let (id, len) = element(file)?;
        match (id, len) {
            // Its elements come next.
            (SEGMENT, _) => {}
            (TRACKS, Some(len)) => {
                let tracks = part(file, len)?;
                return Ok(each(&tracks)
                    .filter(|(id, _)| *id == TRACK)
                    .filter_map(|(_, track)| each(track).find(|(id, _)| *id == VIDEO))
                    .find_map(|(_, video)| described(video)));
            }
            (CLUSTER, _) | (_, None) => return Ok(None),
            (_, Some(len)) => skip(file, len)?,
        }
    }
    Ok(None)
}

fn described(video: &[u8]) -> Option<Immersive> {
    let mut found = Immersive::default();
    let mut is_found = false;
    for (id, contents) in each(video) {
        if id == STEREO {
            let (packing, right_first) = match whole(contents) {
                1 => (Packing::SideBySide, false),
                2 => (Packing::TopBottom, true),
                3 => (Packing::TopBottom, false),
                11 => (Packing::SideBySide, true),
                _ => continue,
            };
            (found.packing, found.right_first) = (packing, right_first);
            is_found = true;
        } else if id == PROJECTION {
            let (mut kind, mut details) = (0, &[][..]);
            for (id, contents) in each(contents) {
                match id {
                    KIND => kind = whole(contents),
                    PRIVATE => details = contents,
                    PITCH => found.tilt[0] = float(contents),
                    ROLL => found.tilt[1] = float(contents),
                    _ => {}
                }
            }
            match kind {
                1 => {
                    found.projection = Projection::Sphere;
                    found.area = bounds(details).unwrap_or_default();
                }
                2 if details.get(4..8).is_none_or(|layout| layout == [0; 4]) => {
                    found.projection = Projection::Cube3x2;
                }
                _ => continue,
            }
            is_found = true;
        }
    }
    is_found.then_some(found)
}

/// The kind of the next element, and the length of its contents. `None` when it goes on until
/// something else begins.
fn element(file: &mut impl Read) -> io::Result<(u32, Option<u64>)> {
    let [first] = bytes(file)?;
    let more = first.leading_zeros();
    if more > 3 {
        return Err(ErrorKind::UnexpectedEof.into());
    }
    let mut id = u32::from(first);
    for _ in 0..more {
        let [byte] = bytes(file)?;
        id = id << 8 | u32::from(byte);
    }
    let [first] = bytes(file)?;
    let more = first.leading_zeros();
    if more > 7 {
        return Err(ErrorKind::UnexpectedEof.into());
    }
    let bits = 7 * (more + 1);
    // The first bit that is set only counts the bytes.
    let mut len = u64::from(first) & !(0x80 >> more);
    for _ in 0..more {
        let [byte] = bytes(file)?;
        len = len << 8 | u64::from(byte);
    }
    Ok((id, (len != (1 << bits) - 1).then_some(len)))
}

/// The elements in a block. Damage ends them.
fn each(mut rest: &[u8]) -> impl Iterator<Item = (u32, &[u8])> {
    std::iter::from_fn(move || {
        let (id, len) = element(&mut rest).ok()?;
        let len = usize::try_from(len?).ok()?;
        let (contents, left) = rest.split_at_checked(len)?;
        rest = left;
        Some((id, contents))
    })
}

fn whole(contents: &[u8]) -> u64 {
    contents
        .iter()
        .fold(0, |all, byte| all << 8 | u64::from(*byte))
}

fn float(contents: &[u8]) -> f32 {
    let value = match *contents {
        [a, b, c, d] => f32::from_be_bytes([a, b, c, d]),
        [a, b, c, d, e, f, g, h] => f64::from_be_bytes([a, b, c, d, e, f, g, h]) as f32,
        _ => 0.0,
    };
    if value.is_finite() { value } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use fm_core::Area;

    use super::*;

    const HEAD: u32 = 0x1A45_DFA3;

    fn make(id: u32, parts: &[&[u8]]) -> Vec<u8> {
        let contents = parts.concat();
        let id = id.to_be_bytes();
        let start = id.iter().position(|byte| *byte != 0).unwrap();
        // A length of four bytes.
        let len = (contents.len() as u32 | 0x1000_0000).to_be_bytes();
        [&id[start..], &len, &contents].concat()
    }

    fn read(video: &[&[u8]]) -> Option<Immersive> {
        let sound = make(TRACK, &[&make(0x83, &[&[2]])]);
        let track = make(TRACK, &[&make(0x83, &[&[1]]), &make(VIDEO, video)]);
        let rest = [make(0xEC, &[&[0; 40]]), make(TRACKS, &[&sound, &track])].concat();
        // A segment of unknown length, as programs write it that stream.
        let file = [
            &make(HEAD, &[&[0; 12]])[..],
            &SEGMENT.to_be_bytes(),
            &[0xFF],
            &rest,
        ];
        immersive(&mut Cursor::new(file.concat())).unwrap()
    }

    #[test]
    fn eyes_and_spheres_are_read() {
        let found = read(&[&make(STEREO, &[&[2]])]).unwrap();
        assert_eq!(found, Immersive::eyes(Packing::TopBottom, true));
        assert_eq!(read(&[&make(STEREO, &[&[0]])]), None);

        let quarter = 0x4000_0000_u32.to_be_bytes();
        let sphere = make(
            PROJECTION,
            &[
                &make(KIND, &[&[1]]),
                &make(PRIVATE, &[&[0; 12], &quarter, &quarter]),
                &make(ROLL, &[&1.5_f64.to_be_bytes()]),
            ],
        );
        let found = read(&[&make(STEREO, &[&[1]]), &sphere]).unwrap();
        assert_eq!(found.packing, Packing::SideBySide);
        assert_eq!(found.area, Area::FRONT);
        assert_eq!(found.tilt, [0.0, 1.5]);

        let flat = make(PROJECTION, &[&make(KIND, &[&[0]])]);
        assert_eq!(read(&[&flat]), None);
        let faces = make(PROJECTION, &[&make(KIND, &[&[2]])]);
        assert_eq!(read(&[&faces]).unwrap().projection, Projection::Cube3x2);
    }
}
