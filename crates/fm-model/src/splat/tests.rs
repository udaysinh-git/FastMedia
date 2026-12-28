use std::io::Write as _;

use fm_core::{Cancel, DecodeError, FormatId};
use glam::Vec3;

use super::pack::coefficients;
use super::*;

/// Keeps everything.
#[derive(Default)]
struct All {
    head: Option<Head>,
    /// Bands that are wanted, when not all of them.
    most: Option<u8>,
    splats: Vec<Splat>,
    harmonics: Vec<u32>,
}

impl Sink for All {
    fn begin(&mut self, head: &Head) -> Result<u8, DecodeError> {
        assert!(self.head.replace(*head).is_none(), "it began twice");
        Ok(self.most.unwrap_or(head.degree))
    }

    fn add(&mut self, part: Part) -> Result<(), DecodeError> {
        assert!(self.head.is_some());
        if !part.base.is_empty() {
            assert_eq!(part.first, self.splats.len());
        }
        self.splats.extend(part.base.iter().map(Splat::unpack));
        self.harmonics.extend(part.harmonics);
        Ok(())
    }
}

fn read(name: &str, bytes: &[u8]) -> (All, bool) {
    let mut all = All::default();
    let is_whole = read_into(&mut all, name, bytes).unwrap();
    (all, is_whole)
}

fn read_into(all: &mut All, name: &str, bytes: &[u8]) -> Result<bool, DecodeError> {
    let length = Some(bytes.len() as u64);
    assert!(is_splat(&bytes[..bytes.len().min(HEAD)], name));
    stream(name, &mut { bytes }, length, all, &Cancel::new())
}

/// The way from colour to the constant harmonic.
fn dc(color: f32) -> f32 {
    (color - 0.5) / 0.282_094_8
}

fn samples() -> Vec<Splat> {
    let half = std::f32::consts::FRAC_1_SQRT_2;
    vec![
        Splat {
            position: [1.0, -2.0, 3.5],
            opacity: 0.8,
            scale: [-3.0, -4.0, -5.0],
            rotation: [half, 0.0, half, 0.0],
            color: [0.9, 0.5, 0.1],
        },
        Splat {
            position: [-0.25, 0.0, 0.125],
            opacity: 0.2,
            scale: [-1.0, -1.0, -2.0],
            rotation: [0.1, 0.7, -0.1, 0.7],
            color: [0.0, 1.0, 0.25],
        },
    ]
}

#[track_caller]
fn assert_near(found: &[Splat], wanted: &[Splat], steps: f32) {
    assert_eq!(found.len(), wanted.len());
    for (found, wanted) in found.iter().zip(wanted) {
        let near = |a: &[f32], b: &[f32], most: f32| {
            let is_near = a.iter().zip(b).all(|(a, b)| (a - b).abs() <= most);
            assert!(is_near, "{found:?}\n{wanted:?}");
        };
        near(&found.position, &wanted.position, 0.002);
        near(&[found.opacity], &[wanted.opacity], 0.003);
        near(&found.scale, &wanted.scale, 0.001 + 0.032 * steps);
        near(&found.color, &wanted.color, 0.001 + 0.004 * steps);
        let dot = |a: &[f32; 4], b: &[f32; 4]| -> f32 { a.iter().zip(b).map(|(a, b)| a * b).sum() };
        let length = dot(&wanted.rotation, &wanted.rotation).sqrt();
        let same = dot(&found.rotation, &wanted.rotation).abs() / length;
        assert!(same > 0.9995, "{found:?}\n{wanted:?}");
    }
}

/// A different value for each coefficient and colour.
fn harmonic(splat: usize, coefficient: usize, color: usize) -> f32 {
    (splat * 60 + coefficient * 3 + color) as f32 / 128.0 - 0.9
}

#[track_caller]
fn assert_harmonics(found: &[u32], splats: usize, degree: u8, most: f32) {
    let size = usize::from(degree) * 4;
    assert_eq!(found.len(), splats * size);
    for (splat, words) in found.chunks(size).enumerate() {
        for number in 0..coefficients(degree) {
            for color in 0..3 {
                let wanted = harmonic(splat, number, color).clamp(-1.0, 1.0);
                let found = unpack_harmonic(words, number, color);
                assert!((found - wanted).abs() < most, "{found} {wanted}");
            }
        }
    }
}

fn ply(degree: u8, coding: &str, splats: &[Splat]) -> Vec<u8> {
    let rest = coefficients(degree);
    let mut names: Vec<String> = [
        "x", "y", "z", "nx", "ny", "nz", "f_dc_0", "f_dc_1", "f_dc_2",
    ]
    .map(str::to_owned)
    .into();
    names.extend((0..rest * 3).map(|number| format!("f_rest_{number}")));
    names.extend(["opacity", "scale_0", "scale_1", "scale_2"].map(str::to_owned));
    names.extend(["rot_0", "rot_1", "rot_2", "rot_3"].map(str::to_owned));
    let mut out = format!(
        "ply\nformat {coding} 1.0\nelement vertex {}\n",
        splats.len()
    );
    for name in &names {
        out += &format!("property float {name}\n");
    }
    out += "end_header\n";
    let mut out = out.into_bytes();
    for (number, splat) in splats.iter().enumerate() {
        let mut row = splat.position.to_vec();
        row.extend([0.0; 3]);
        row.extend(splat.color.map(dc));
        for color in 0..3 {
            row.extend((0..rest).map(|at| harmonic(number, at, color)));
        }
        row.push((splat.opacity / (1.0 - splat.opacity)).ln());
        row.extend(splat.scale);
        // Training leaves them at any length.
        row.extend(splat.rotation.map(|part| part * 3.0));
        for value in &row {
            match coding {
                "ascii" => out.extend(format!("{value} ").bytes()),
                "binary_big_endian" => out.extend(value.to_be_bytes()),
                _ => out.extend(value.to_le_bytes()),
            }
        }
        if coding == "ascii" {
            out.push(b'\n');
        }
    }
    out
}

#[test]
fn a_ply_of_the_training_is_read() {
    for coding in ["binary_little_endian", "binary_big_endian", "ascii"] {
        for degree in 0..=3 {
            let (all, is_whole) = read("a.ply", &ply(degree, coding, &samples()));
            let head = all.head.unwrap();
            assert!(is_whole && head.is_y_down && !head.antialiased);
            assert_eq!((head.count, head.degree), (2, degree));
            assert_near(&all.splats, &samples(), 0.0);
            assert_harmonics(&all.harmonics, 2, degree, 0.005);
        }
    }
}

#[test]
fn only_the_wanted_bands_are_kept() {
    let mut all = All {
        most: Some(1),
        ..All::default()
    };
    let file = ply(3, "binary_little_endian", &samples());
    assert!(read_into(&mut all, "a.ply", &file).unwrap());
    assert_harmonics(&all.harmonics, 2, 1, 0.005);
}

#[test]
fn many_splats_come_in_parts_and_a_cut_file_gives_what_it_has() {
    let count = PART + 10;
    let splats: Vec<Splat> = (0..count)
        .map(|number| Splat {
            position: [number as f32, 0.0, 0.0],
            ..samples()[0]
        })
        .collect();
    let file = ply(0, "binary_little_endian", &splats);
    let (all, is_whole) = read("a.ply", &file);
    assert!(is_whole);
    assert_eq!(all.splats.len(), count);
    assert_eq!(all.splats[count - 1].position[0], (count - 1) as f32);
    let (all, is_whole) = read("a.ply", &file[..file.len() - 30]);
    assert!(!is_whole);
    assert_eq!(all.splats.len(), count - 1);
}

#[test]
fn a_mesh_is_no_splat() {
    let mesh = b"ply\nformat ascii 1.0\nelement vertex 1\nproperty float x\nend_header\n0\n";
    assert!(!is_splat(mesh, "a.ply"));
    // Points with the colours of splats have no shape.
    let points = b"ply\nformat ascii 1.0\nelement vertex 1\nproperty float f_dc_0\nend_header\n0\n";
    assert!(!is_splat(points, "a.ply"));
}

#[test]
fn a_splat_without_numbers_is_not_seen() {
    let broken = Splat {
        position: [f32::NAN, 0.0, 0.0],
        ..samples()[0]
    };
    assert_eq!(broken.pack(), [0; BASE_WORDS]);
}

#[test]
fn a_raw_file_is_read() {
    let mut file = Vec::new();
    for splat in samples() {
        let numbers = splat.position.into_iter().chain(splat.scale.map(f32::exp));
        file.extend(numbers.flat_map(f32::to_le_bytes));
        let [r, g, b] = splat.color;
        file.extend([r, g, b, splat.opacity].map(|value| (value * 255.0).round() as u8));
        let length = splat
            .rotation
            .iter()
            .map(|part| part * part)
            .sum::<f32>()
            .sqrt();
        file.extend(
            splat
                .rotation
                .map(|part| (part / length * 128.0 + 128.0) as u8),
        );
    }
    let (all, is_whole) = read("a.splat", &file);
    assert!(is_whole);
    assert_eq!(all.head.unwrap().degree, 0);
    assert_near(&all.splats, &samples(), 1.0);
    let (all, is_whole) = read("a.splat", &file[..40]);
    assert!(!is_whole && all.splats.len() == 1);
    let mut all = All::default();
    let empty = stream(
        "a.splat",
        &mut { &b""[..] },
        Some(0),
        &mut all,
        &Cancel::new(),
    );
    assert!(empty.is_err());
}

/// The arrays of an SPZ file, in their order.
fn spz_arrays(version: u32, degree: u8, splats: &[Splat]) -> [Vec<u8>; 6] {
    let mut arrays: [Vec<u8>; 6] = Default::default();
    for (number, splat) in splats.iter().enumerate() {
        for side in splat.position {
            let fixed = (side * 4096.0).round() as i32;
            arrays[0].extend(&fixed.to_le_bytes()[..3]);
        }
        arrays[1].push((splat.opacity * 255.0).round() as u8);
        let byte = |value: f32| value.round().clamp(0.0, 255.0) as u8;
        arrays[2].extend(
            splat
                .color
                .map(|color| byte((dc(color) * 0.15 + 0.5) * 255.0)),
        );
        arrays[3].extend(splat.scale.map(|scale| byte((scale + 10.0) * 16.0)));
        let length = splat
            .rotation
            .iter()
            .map(|part| part * part)
            .sum::<f32>()
            .sqrt();
        let [w, x, y, z] = splat.rotation.map(|part| part / length);
        if version == 2 {
            let sign = w.signum();
            arrays[4].extend([x, y, z].map(|part| byte(part * sign * 127.5 + 127.5)));
        } else {
            let turn = [x, y, z, w];
            let mut largest = 0;
            for side in 1..4 {
                if turn[side].abs() > turn[largest].abs() {
                    largest = side;
                }
            }
            let mut word = largest as u32;
            for side in (0..4).filter(|side| *side != largest) {
                let is_negative = (turn[side] < 0.0) != (turn[largest] < 0.0);
                let size = turn[side].abs() * std::f32::consts::SQRT_2 * 511.0;
                word = word << 10 | u32::from(is_negative) << 9 | size.round() as u32;
            }
            arrays[4].extend(word.to_le_bytes());
        }
        for at in 0..(usize::from(degree) + 1).pow(2) - 1 {
            for color in 0..3 {
                arrays[5].push(byte(harmonic(number, at, color) * 128.0 + 128.0));
            }
        }
    }
    arrays
}

fn spz_header(version: u32, degree: u8, count: usize) -> Vec<u8> {
    let mut header = MAGIC_OF_SPZ.to_vec();
    header.extend(version.to_le_bytes());
    header.extend((count as u32).to_le_bytes());
    header.extend([degree, 12, 1, 0]);
    header
}

const MAGIC_OF_SPZ: &[u8] = b"NGSP";

#[test]
fn spz_files_of_all_versions_are_read() {
    for (version, degree) in [(2, 0), (2, 3), (3, 1), (3, 4), (4, 0), (4, 2), (4, 3)] {
        let arrays = spz_arrays(version, degree, &samples());
        let mut file = spz_header(version, degree, 2);
        if version == 4 {
            use ruzstd::encoding::{CompressionLevel, compress_to_vec};
            let streams: Vec<(usize, Vec<u8>)> = arrays
                .iter()
                .filter(|array| !array.is_empty())
                .map(|array| {
                    let packed = compress_to_vec(array.as_slice(), CompressionLevel::Fastest);
                    (array.len(), packed)
                })
                .collect();
            file[15] = streams.len() as u8;
            // Eight bytes of an extension stand between the header and the list.
            file.extend(40_u32.to_le_bytes());
            file.extend([0; 12 + 8]);
            for (length, packed) in &streams {
                file.extend((packed.len() as u64).to_le_bytes());
                file.extend((*length as u64).to_le_bytes());
            }
            file.extend(streams.into_iter().flat_map(|(_, packed)| packed));
        } else {
            let mut packer = flate2::write::GzEncoder::new(Vec::new(), Default::default());
            packer.write_all(&file).unwrap();
            for array in &arrays {
                packer.write_all(array).unwrap();
            }
            file = packer.finish().unwrap();
        }
        let (all, is_whole) = read("a.spz", &file);
        let head = all.head.unwrap();
        assert!(is_whole && head.antialiased && !head.is_y_down);
        assert_eq!((head.format, head.degree), (FormatId::Spz, degree.min(3)));
        // A byte of colour is a larger step here, since it covers a wider range.
        assert_near(&all.splats, &samples(), 1.0);
        assert_harmonics(&all.harmonics, 2, degree.min(3), 0.01);
    }
}

#[test]
fn a_packed_ply_is_read() {
    let splats = samples();
    let mut text = String::from("ply\nformat binary_little_endian 1.0\nelement chunk 1\n");
    for name in ["min", "max", "min_scale", "max_scale"] {
        for side in ["x", "y", "z"] {
            text += &format!("property float {name}_{side}\n");
        }
    }
    text += "element vertex 2\n";
    for name in ["position", "rotation", "scale", "color"] {
        text += &format!("property uint packed_{name}\n");
    }
    text += "element sh 2\n";
    for number in 0..9 {
        text += &format!("property uchar f_rest_{number}\n");
    }
    text += "end_header\n";
    let mut file = text.into_bytes();
    let ranges = [[-4.0; 3], [4.0; 3], [-6.0; 3], [0.0; 3]];
    file.extend(
        ranges
            .as_flattened()
            .iter()
            .flat_map(|side: &f32| side.to_le_bytes()),
    );
    let unit =
        |value: f32, bits: u32| (value.clamp(0.0, 1.0) * ((1 << bits) - 1) as f32).round() as u32;
    let three = |[x, y, z]: [f32; 3]| unit(x, 11) << 21 | unit(y, 10) << 11 | unit(z, 11);
    for splat in &splats {
        let length = splat
            .rotation
            .iter()
            .map(|part| part * part)
            .sum::<f32>()
            .sqrt();
        let turn = splat.rotation.map(|part| part / length);
        // Both samples have one of their largest parts at y or x.
        let largest = if turn[2] > 0.5 { 2 } else { 1 };
        let mut word = largest as u32;
        for side in (0..4).filter(|side| *side != largest) {
            word = word << 10 | unit(turn[side] * std::f32::consts::FRAC_1_SQRT_2 + 0.5, 10);
        }
        let [r, g, b] = splat.color.map(|color| unit(color, 8));
        let words = [
            three(splat.position.map(|side| (side + 4.0) / 8.0)),
            word,
            three(splat.scale.map(|side| (side + 6.0) / 6.0)),
            r << 24 | g << 16 | b << 8 | unit(splat.opacity, 8),
        ];
        file.extend(words.iter().flat_map(|word| word.to_le_bytes()));
    }
    for number in 0..2 {
        for color in 0..3 {
            for at in 0..3 {
                let value = harmonic(number, at, color) / 8.0 + 0.5;
                file.push((value * 256.0) as u8);
            }
        }
    }
    let (all, is_whole) = read("a.ply", &file);
    assert!(is_whole);
    for (found, wanted) in all.splats.iter().zip(&splats) {
        let far = Vec3::from_array(found.position).distance(Vec3::from_array(wanted.position));
        assert!(far < 0.01, "{found:?}");
    }
    let round = |splat: &Splat| Splat {
        position: [0.0; 3],
        ..*splat
    };
    let found: Vec<Splat> = all.splats.iter().map(round).collect();
    let wanted: Vec<Splat> = splats.iter().map(round).collect();
    assert_near(&found, &wanted, 1.0);
    assert_harmonics(&all.harmonics, 2, 1, 0.03);
    // The groups do not fit the number of splats.
    let wrong = String::from_utf8_lossy(&file[..60]).replace("chunk 1", "chunk 3");
    let mut wrong = wrong.into_bytes();
    wrong.extend(&file[60..]);
    assert!(read_into(&mut All::default(), "a.ply", &wrong).is_err());
}

#[test]
fn a_wrong_count_takes_no_memory() {
    let file = ply(3, "binary_little_endian", &samples());
    let text = b"element vertex 2";
    let at = file
        .windows(text.len())
        .position(|found| found == text)
        .unwrap();
    let mut wrong = file[..at].to_vec();
    wrong.extend(b"element vertex 4000000000");
    wrong.extend(&file[at + text.len()..]);
    let (all, is_whole) = read("a.ply", &wrong);
    assert!(!is_whole);
    assert_eq!(all.head.unwrap().count, 2);
}

#[test]
fn far_splats_do_not_move_the_view() {
    let mut places: Vec<[f32; 4]> = (0..1000)
        .map(|number| {
            let turn = number as f32;
            [5.0 + turn.sin(), turn.cos(), 0.0, 1.0]
        })
        .collect();
    places.extend([[1e6, 1e6, 0.0, 1.0]; 10]);
    let extent = Extent::of(places.iter().copied(), places.len()).unwrap();
    assert!(
        extent.middle.distance(Vec3::new(5.0, 0.0, 0.0)) < 0.1,
        "{extent:?}"
    );
    assert!((0.9..1.2).contains(&extent.radius), "{extent:?}");
    assert!(Extent::of(std::iter::empty(), 0).is_none());
}

#[test]
fn a_click_finds_the_first_solid_splat() {
    let ray = crate::Ray {
        origin: Vec3::ZERO,
        direction: Vec3::Z,
    };
    let places = [
        [0.0, 0.0, 9.0, 1.0],
        [0.0, 0.01, 2.0, 0.1],
        [0.0, 0.0, 5.0, 0.95],
        [3.0, 0.0, 3.0, 1.0],
        [0.0, 0.0, -1.0, 1.0],
    ];
    let depth = depth_of_pick(places.into_iter(), &ray, 0.0, 0.02);
    assert_eq!(depth, Some(5.0));
    assert_eq!(
        depth_of_pick(places[3..].iter().copied(), &ray, 0.0, 0.02),
        None
    );
}

#[test]
fn the_cameras_say_what_is_up() {
    // Ahead along +Z with +Y down, as the first camera of most captures.
    let text = r#"[{"id": 0, "position": [0, 1, -4], "rotation": [[1,0,0],[0,1,0],[0,0,1]]},
        {"id": 1, "position": [1, 1, -4], "rotation": [[1,0,0],[0,1,0],[0,0,1]], "fx": 9}]"#;
    let folder = tempfile::tempdir().unwrap();
    let deep = folder.path().join("point_cloud/iteration_7");
    std::fs::create_dir_all(&deep).unwrap();
    std::fs::write(folder.path().join("cameras.json"), text).unwrap();
    let cameras = Cameras::beside(&deep.join("point_cloud.ply"), &Cancel::new()).unwrap();
    assert!(cameras.up.distance(Vec3::NEG_Y) < 1e-6);
    let root = cameras.to_y_up();
    assert!(root.transform_vector3(cameras.up).distance(Vec3::Y) < 1e-5);
    assert!(
        root.transform_vector3(cameras.first.1)
            .distance(Vec3::NEG_Z)
            < 1e-5
    );
    assert!(Cameras::read(b"[]").is_none() && Cameras::read(b"{").is_none());
}
