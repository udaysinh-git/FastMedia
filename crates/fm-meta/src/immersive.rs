//! Whether a picture or a film covers a sphere or has a view for each eye. What the file says
//! counts first, then clear tags in its name. All else is only a reason to offer it.

use std::io::{self, ErrorKind, Read, Seek, SeekFrom};

use fm_core::{Area, Immersive, Packing, Projection, Size};

use crate::container::bytes;
use crate::xmp::{jpeg_segment, property, xmp_packet};
use crate::{matroska, mp4, read_exif};

/// Makers of cameras that write whole spheres. Some also make other cameras.
const MAKERS: [&str; 12] = [
    "ricoh",
    "insta360",
    "arashi vision",
    "gopro",
    "samsung",
    "lge",
    "lg electronics",
    "xiaoyi",
    "kandao",
    "dji",
    "nikon",
    "labpano",
];

/// What was found out about a file before the size of its picture is known.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Clues {
    said: Option<Immersive>,
    /// Its camera may be one for whole spheres.
    is_camera: bool,
    name: Named,
}

/// How to show a file.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Judged {
    pub how: Immersive,
    /// It looks like this, but nothing says so.
    pub offer: Option<Immersive>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Named {
    eyes: Option<Immersive>,
    /// Other people use the same letters for something else.
    is_vague: bool,
    /// The part of the sphere.
    area: Option<Area>,
}

impl Clues {
    /// Reads the headers of a file. `name` is its file name.
    pub fn read(file: &mut (impl Read + Seek), name: &str) -> io::Result<Self> {
        let mut clues = Self::of_name(name);
        clues.said = match said(file) {
            Err(error) if error.kind() == ErrorKind::UnexpectedEof => None,
            found => found?,
        };
        if clues.said.is_none()
            && let Ok(Some(exif)) = read_exif(file)
            && let Some(make) = exif.make
        {
            let make = make.to_lowercase();
            clues.is_camera = MAKERS.iter().any(|maker| make.starts_with(maker));
        }
        Ok(clues)
    }

    /// Without a look into the file.
    pub fn of_name(name: &str) -> Self {
        Self {
            name: Named::of(name),
            ..Self::default()
        }
    }

    /// `size` is that of the upright picture.
    pub fn judge(&self, size: Size, is_film: bool) -> Judged {
        let shape = size.width as f32 / size.height.max(1) as f32;
        let mut how = self.said.unwrap_or_default();
        if !how.has_two_eyes()
            && let Some(eyes) = self.name.eyes
            && (!self.name.is_vague || is_likely(eyes.packing, shape, is_film))
        {
            how.packing = eyes.packing;
            how.right_first = eyes.right_first;
            how.squeezed = eyes.squeezed;
        }
        // A sweep of less than half of the way round looks better as it is.
        if how.projection == Projection::Sphere && how.area.width < 0.499 {
            let flat = Immersive {
                projection: Projection::Flat,
                ..how
            };
            return Judged {
                how: flat,
                offer: Some(how),
            };
        }
        if !how.is_flat() {
            return Judged { how, offer: None };
        }
        Judged {
            how,
            offer: self.offer(how, size, shape),
        }
    }

    fn offer(&self, how: Immersive, size: Size, shape: f32) -> Option<Immersive> {
        let is_near = |shape: f32, wanted: f32| (shape / wanted - 1.0).abs() < 0.03;
        let Some(area) = self.name.area else {
            let is_sphere = self.is_camera && !how.has_two_eyes() && is_near(shape, 2.0);
            return is_sphere.then(|| Immersive::sphere(Area::WHOLE));
        };
        let mut offer = Immersive {
            projection: Projection::Sphere,
            area,
            ..how
        };
        if !how.has_two_eyes() {
            let wanted = if area == Area::FRONT { 1.0 } else { 2.0 };
            if area == Area::FRONT && is_near(shape, 2.0) {
                // Two halves of a sphere, as every camera for 180 degrees stores them.
                offer.packing = Packing::SideBySide;
            } else if !is_near(shape, wanted) {
                return None;
            }
        }
        (!size.is_empty()).then_some(offer)
    }
}

/// Whether two views with a usual shape fit into a picture.
fn is_likely(packing: Packing, shape: f32, is_film: bool) -> bool {
    match (packing, is_film) {
        (Packing::SideBySide, true) => shape >= 1.7,
        (Packing::SideBySide, false) => shape >= 2.6,
        (Packing::TopBottom, true) => !(1.2..1.7).contains(&shape),
        (Packing::TopBottom, false) => (0.65..0.95).contains(&shape),
        _ => false,
    }
}

impl Named {
    fn of(name: &str) -> Self {
        let name = name.rsplit_once('.').map_or(name, |(stem, end)| {
            if end.eq_ignore_ascii_case("jps") || end.eq_ignore_ascii_case("pns") {
                name
            } else {
                stem
            }
        });
        let name = name.to_lowercase();
        let words: Vec<&str> = name
            .split(|c: char| !c.is_alphanumeric())
            .filter(|word| !word.is_empty())
            .collect();
        let mut found = Self::default();
        let is_crossed = words
            .iter()
            .any(|word| matches!(*word, "crosseyed" | "crossed" | "crossview" | "xeyed"));
        let mut is_stereo = false;
        for (at, word) in words.iter().enumerate() {
            use Packing::{SideBySide, TopBottom};
            let (packing, right_first, is_vague) = match *word {
                "360" | "vr360" | "360x180" => {
                    found.area = Some(Area::WHOLE);
                    continue;
                }
                "180" | "vr180" | "180x180" => {
                    found.area = Some(Area::FRONT);
                    continue;
                }
                "3d" | "stereo" | "stereoscopic" | "vr" => {
                    is_stereo = true;
                    continue;
                }
                "sbs" | "hsbs" | "fsbs" | "halfsbs" | "fullsbs" | "3dh" | "3dsbs" => {
                    (SideBySide, is_crossed, false)
                }
                // Without another word the files of these kinds are for crossed eyes.
                "jps" | "pns" if at + 1 == words.len() => {
                    if found.eyes.is_none() {
                        found.eyes = Some(Immersive::eyes(SideBySide, true));
                    }
                    found.is_vague = false;
                    continue;
                }
                "hou" | "htab" | "halfou" | "halftab" | "3dv" | "3dou" | "3dtb" => {
                    (TopBottom, false, false)
                }
                "lr" => (SideBySide, false, true),
                "rl" => (SideBySide, true, true),
                "tb" | "ou" | "tab" | "ab" => (TopBottom, false, true),
                "bt" => (TopBottom, true, true),
                _ => continue,
            };
            // `Half-OU` and `H-SBS`.
            let before = at.checked_sub(1).and_then(|at| words.get(at)).copied();
            let is_half = matches!(before, Some("h" | "half"));
            let is_full = matches!(before, Some("f" | "full"));
            let squeezed = match *word {
                "hsbs" | "halfsbs" | "hou" | "htab" | "halfou" | "halftab" => Some(true),
                "fsbs" | "fullsbs" => Some(false),
                _ if is_half => Some(true),
                _ if is_full => Some(false),
                _ => None,
            };
            // `_3dh_LR` names the order after the layout.
            let is_better = found.eyes.is_none_or(|eyes| {
                found.is_vague || (is_vague && eyes.packing == packing && right_first)
            });
            if is_better {
                found.is_vague =
                    is_vague && squeezed.is_none() && (found.is_vague || found.eyes.is_none());
                found.eyes = Some(Immersive {
                    squeezed,
                    ..Immersive::eyes(packing, right_first)
                });
            }
        }
        found.is_vague &= !is_stereo && found.area.is_none();
        found
    }
}

/// What the file itself says.
fn said(file: &mut (impl Read + Seek)) -> io::Result<Option<Immersive>> {
    file.rewind()?;
    let head: [u8; 12] = bytes(file)?;
    match head {
        [0x1A, 0x45, 0xDF, 0xA3, ..] => return matroska::immersive(file),
        [_, _, _, _, kind @ .., _, _, _, _]
            if matches!(
                &kind,
                b"ftyp" | b"moov" | b"wide" | b"mdat" | b"free" | b"skip"
            ) =>
        {
            if let Some(found) = mp4::immersive(file)? {
                return Ok(Some(found));
            }
        }
        [0xFF, 0xD8, ..] => {
            file.seek(SeekFrom::Start(2))?;
            if let Some(block) = jpeg_segment(file, 0xE3, b"_JPSJPS_")?
                && let Some(found) = jps(&block)
            {
                return Ok(Some(found));
            }
        }
        _ => {}
    }
    Ok(xmp_packet(file)?.and_then(|packet| panorama(&packet, "GPano")))
}

/// The descriptor of a JPS file, after the length of its block.
fn jps(block: &[u8]) -> Option<Immersive> {
    let [_, flags, layout, 1] = *block.get(2..6)? else {
        return None;
    };
    let (packing, half) = match layout {
        2 => (Packing::SideBySide, 2),
        3 => (Packing::TopBottom, 1),
        _ => return None,
    };
    Some(Immersive {
        squeezed: Some(flags & half != 0),
        ..Immersive::eyes(packing, flags & 4 == 0)
    })
}

/// The values of Google for spheres. `family` is their prefix: `GPano` in pictures, and
/// `GSpherical` in films.
pub(crate) fn panorama(packet: &[u8], family: &str) -> Option<Immersive> {
    let text = |name: &str| property(packet, &format!("{family}:{name}"));
    let number = |name: &str| text(name)?.parse::<f32>().ok().filter(|n| n.is_finite());
    let is_off = |name: &str| text(name).is_some_and(|value| value.eq_ignore_ascii_case("false"));
    if is_off("UsePanoramaViewer") || is_off("Spherical") {
        return None;
    }
    let kind = text("ProjectionType")?.to_lowercase();
    let mut found = match kind.as_str() {
        "equirectangular" => Immersive::sphere(area(&number).unwrap_or_default()),
        "cubemap" => Immersive {
            projection: Projection::Cube3x2,
            ..Immersive::default()
        },
        _ => return None,
    };
    match text("StereoMode").unwrap_or_default() {
        "left-right" => found.packing = Packing::SideBySide,
        "top-bottom" => found.packing = Packing::TopBottom,
        _ => {}
    }
    found.tilt = ["PosePitchDegrees", "PoseRollDegrees"].map(|name| number(name).unwrap_or(0.0));
    // Both are angles to the north, and the camera looks at the middle of the picture.
    let camera = number("PoseHeadingDegrees").unwrap_or(0.0);
    let heading = number("InitialViewHeadingDegrees").map_or(0.0, |heading| heading - camera);
    found.start = [heading, number("InitialViewPitchDegrees").unwrap_or(0.0)];
    Some(found)
}

fn area(number: &impl Fn(&str) -> Option<f32>) -> Option<Area> {
    let width = number("FullPanoWidthPixels").filter(|size| *size >= 1.0)?;
    let height = number("FullPanoHeightPixels").filter(|size| *size >= 1.0)?;
    let area = Area {
        x: number("CroppedAreaLeftPixels").unwrap_or(0.0) / width,
        y: number("CroppedAreaTopPixels").unwrap_or(0.0) / height,
        width: number("CroppedAreaImageWidthPixels").unwrap_or(width) / width,
        height: number("CroppedAreaImageHeightPixels").unwrap_or(height) / height,
    };
    area.checked()
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    const WIDE: Size = Size::new(4096, 2048);

    fn jpeg(kind: u8, contents: &[u8]) -> Vec<u8> {
        let len = (contents.len() as u16 + 2).to_be_bytes();
        [&[0xFF, 0xD8, 0xFF, kind][..], &len, contents, &[0xFF, 0xD9]].concat()
    }

    fn with_xmp(values: &str) -> Vec<u8> {
        let packet = format!("http://ns.adobe.com/xap/1.0/\0<rdf:Description {values}/>");
        jpeg(0xE1, packet.as_bytes())
    }

    fn judge(file: Vec<u8>, name: &str, size: Size) -> Judged {
        let clues = Clues::read(&mut Cursor::new(file), name).unwrap();
        clues.judge(size, false)
    }

    #[test]
    fn a_panorama_says_so() {
        let file = with_xmp(
            r#"GPano:ProjectionType="equirectangular" GPano:PoseHeadingDegrees="350"
            GPano:InitialViewHeadingDegrees="20" GPano:PosePitchDegrees="-3""#,
        );
        let how = judge(file, "a.jpg", WIDE).how;
        assert_eq!(how.projection, Projection::Sphere);
        assert_eq!(how.area, Area::WHOLE);
        assert_eq!(how.start, [-330.0, 0.0]);
        assert_eq!(how.tilt, [-3.0, 0.0]);

        let other = with_xmp(r#"GPano:ProjectionType="cylindrical""#);
        assert_eq!(judge(other, "a.jpg", WIDE), Judged::default());
    }

    #[test]
    fn a_part_of_the_sphere_keeps_its_place() {
        let crop = |width: u32| {
            with_xmp(&format!(
                r#"GPano:ProjectionType="equirectangular" GPano:FullPanoWidthPixels="8000"
                GPano:FullPanoHeightPixels="4000" GPano:CroppedAreaImageWidthPixels="{width}"
                GPano:CroppedAreaImageHeightPixels="1000" GPano:CroppedAreaLeftPixels="1000"
                GPano:CroppedAreaTopPixels="1500""#
            ))
        };
        let area = |width| Area {
            x: 0.125,
            y: 0.375,
            width,
            height: 0.25,
        };
        let long = judge(crop(6000), "a.jpg", WIDE);
        assert_eq!((long.how.area, long.offer), (area(0.75), None));
        let short = judge(crop(2000), "a.jpg", WIDE);
        assert!(short.how.is_flat());
        assert_eq!(short.offer.map(|offer| offer.area), Some(area(0.25)));
    }

    #[test]
    fn the_shape_alone_offers_nothing() {
        let plain = jpeg(0xE1, b"nothing");
        assert_eq!(judge(plain.clone(), "a.jpg", WIDE), Judged::default());

        // A directory with the maker as its only entry.
        let make =
            b"Exif\0\0MM\0\x2a\0\0\0\x08\0\x01\x01\x0F\0\x02\0\0\0\x06\0\0\0\x1a\0\0\0\0RICOH\0";
        let judged = judge(jpeg(0xE1, make), "a.jpg", WIDE);
        assert!(judged.how.is_plain());
        assert_eq!(judged.offer, Some(Immersive::sphere(Area::WHOLE)));
        let other = judge(jpeg(0xE1, make), "a.jpg", Size::new(3000, 2000));
        assert_eq!(other, Judged::default());

        let named = judge(plain, "park_360.jpg", WIDE);
        assert_eq!(named.offer, Some(Immersive::sphere(Area::WHOLE)));
        assert!(named.how.is_plain());
    }

    #[test]
    fn jps_files_say_which_eye_is_first() {
        let descriptor = |flags| [b"_JPSJPS_\0\x04".as_slice(), &[0, flags, 2, 1]].concat();
        let how = |flags| judge(jpeg(0xE3, &descriptor(flags)), "a.jpg", WIDE).how;
        assert!(how(0).right_first);
        assert_eq!(how(0).squeezed, Some(false));
        assert!(!how(4).right_first);
        assert_eq!(how(6).squeezed, Some(true));
        let silent = judge(jpeg(0xE1, b""), "a.JPS", WIDE).how;
        assert_eq!(silent, Immersive::eyes(Packing::SideBySide, true));
    }

    #[test]
    fn names_tell_the_eyes_when_the_shape_fits() {
        let film = |name: &str, size| {
            let how = Clues::of_name(name).judge(size, true).how;
            (how.packing, how.right_first)
        };
        let full = Size::new(1920, 1080);
        assert_eq!(film("Film_SBS.mkv", full), (Packing::SideBySide, false));
        assert_eq!(film("film.3dh.mp4", full), (Packing::SideBySide, false));
        assert_eq!(film("film_LR.mp4", full), (Packing::SideBySide, false));
        assert_eq!(film("film_RL.mp4", full), (Packing::SideBySide, true));
        assert_eq!(
            film("film 3D Half-OU.mkv", full),
            (Packing::TopBottom, false)
        );
        assert_eq!(film("film_TB.mp4", full), (Packing::TopBottom, false));
        assert_eq!(film("film_LR.mp4", Size::new(1440, 1080)).0, Packing::One);
        assert_eq!(film("Lord.mkv", full).0, Packing::One);
        // As Lightroom users name their pictures.
        let photo = Clues::of_name("IMG_1_LR.jpg").judge(Size::new(6000, 4000), false);
        assert_eq!(photo, Judged::default());

        let half = Clues::of_name("a.H-SBS.mkv").judge(full, true).how;
        assert_eq!(half.squeezed, Some(true));
    }

    #[test]
    fn names_of_films_for_glasses_offer_both() {
        let judged = Clues::of_name("a_180_180x180_3dh_LR.mp4").judge(WIDE, true);
        assert_eq!(judged.how.packing, Packing::SideBySide);
        let offer = judged.offer.unwrap();
        assert_eq!(offer.area, Area::FRONT);
        assert_eq!(offer.packing, Packing::SideBySide);
        let plain = Clues::of_name("Xbox 360 trailer.mp4").judge(Size::new(1920, 1080), true);
        assert_eq!(plain, Judged::default());
    }
}
