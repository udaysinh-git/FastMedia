use moxcms::{ColorProfile, LutDataType, LutStore, LutType, LutWarehouse, Matrix3d, ToneReprCurve};
use proptest::prelude::*;

use super::*;
use crate::primaries;

fn convert(source: ColorSource<'_>, layout: Layout, alpha: bool, from: &[u8]) -> Vec<u8> {
    let converter = Converter::new(source, layout, alpha).unwrap();
    let pixels = from.len() / layout.bytes();
    let mut to = vec![0xaa; pixels * converter.output().bytes()];
    converter.convert(from, &mut to);
    to
}

fn halves(bytes: &[u8]) -> Vec<[f32; 4]> {
    let halves = bytes.as_chunks::<8>().0.iter();
    halves
        .map(|pixel| {
            let values = pixel.as_chunks::<2>().0;
            [0, 1, 2, 3].map(|i| half::to_f32(u16::from_ne_bytes(values[i])))
        })
        .collect()
}

fn assert_near(found: [f32; 4], expected: [f32; 4], limit: f32) {
    for (a, b) in found.iter().zip(expected) {
        assert!((a - b).abs() <= limit, "{found:?} is not {expected:?}");
    }
}

fn srgb8([r, g, b]: [f32; 3]) -> [u8; 3] {
    [r, g, b].map(|v| SrgbBytes::get().encode(v))
}

/// What an sRGB display shows for linear Rec.2020.
fn shown([r, g, b]: [f32; 3]) -> [u8; 3] {
    let back = glam::Mat3::from_cols_array_2d(&primaries::srgb()).inverse();
    srgb8((back * glam::Vec3::new(r, g, b)).to_array())
}

const fn cicp(primaries: u8, transfer: u8) -> ColorSource<'static> {
    ColorSource::Cicp {
        primaries,
        transfer,
        matrix: 0,
        full_range: true,
    }
}

#[test]
fn srgb_and_p3_bytes_stay_as_they_are() {
    let pixels: Vec<u8> = (0..=255).collect();
    let mut opaque = pixels.clone();
    opaque.iter_mut().skip(3).step_by(4).for_each(|a| *a = 255);
    for source in [ColorSource::Srgb, ColorSource::DisplayP3, cicp(1, 13)] {
        assert_eq!(convert(source, Layout::Rgba8, false, &pixels), opaque);
    }
    let p3 = Converter::new(ColorSource::DisplayP3, Layout::Rgba8, false).unwrap();
    assert_eq!(p3.output(), Output::Srgb8);
    assert_eq!(p3.to_working(), primaries::display_p3());
}

#[test]
fn alpha_is_multiplied_in_linear_light() {
    let found = convert(
        ColorSource::Srgb,
        Layout::Rgba8,
        true,
        &[255, 255, 255, 128, 90, 10, 200, 255, 90, 10, 200, 0],
    );
    // 188 is one half in linear light.
    assert_eq!(found[..4], [188, 188, 188, 128]);
    assert_eq!(found[4..], [90, 10, 200, 255, 0, 0, 0, 0]);
}

#[test]
fn profiles_of_srgb_change_nothing() {
    let mut profile = ColorProfile::new_srgb();
    profile.cicp = None;
    // As in the profile that most files carry: 1024 points instead of a formula.
    let points = (0..1024).map(|i| (Curve::SRGB.eval(i as f32 / 1023.0) * 65535.0).round() as u16);
    let curve = Some(ToneReprCurve::Lut(points.collect()));
    profile.red_trc = curve.clone();
    profile.green_trc = curve.clone();
    profile.blue_trc = curve;
    let profile = profile.encode().unwrap();
    let source = ColorSource::Icc(&profile);
    let converter = Converter::new(source, Layout::Rgba8, false).unwrap();
    assert_eq!(converter.to_working(), primaries::srgb());
    let pixels: Vec<u8> = (0..255).flat_map(|v| [v, 255 - v, 7, 255]).collect();
    assert_eq!(convert(source, Layout::Rgba8, false, &pixels), pixels);
}

/// The numbers were worked out from the published primaries with numpy.
#[test]
fn known_patches_of_adobe_rgb() {
    let profile = ColorProfile::new_adobe_rgb().encode().unwrap();
    let source = ColorSource::Icc(&profile);
    for (stored, expected) in [
        ([100u8, 150, 200], [66, 151, 203]),
        ([180, 140, 90], [195, 141, 86]),
        ([255, 255, 255], [255, 255, 255]),
        ([128, 128, 128], [129, 129, 129]),
    ] {
        let [r, g, b] = stored;
        let converter = Converter::new(source, Layout::Rgba8, false).unwrap();
        let bytes = convert(source, Layout::Rgba8, false, &[r, g, b, 255]);
        let light = [0, 1, 2].map(|c| Curve::SRGB.eval(f32::from(bytes[c]) / 255.0));
        let [r8, g8, b8, _] =
            multiply(&converter.to_working(), [light[0], light[1], light[2], 1.0]);
        let wide: Vec<u8> = [r, g, b, 255]
            .iter()
            .flat_map(|v| (u16::from(*v) * 257).to_ne_bytes())
            .collect();
        let [r16, g16, b16, _] = halves(&convert(source, Layout::Rgba16, false, &wide))[0];
        for found in [shown([r8, g8, b8]), shown([r16, g16, b16])] {
            let near = found.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 1);
            assert!(near, "{stored:?} is shown as {found:?}, not {expected:?}");
        }
    }
}

#[test]
fn grey_profiles_give_grey() {
    let profile = ColorProfile::new_gray_with_gamma(1.0).encode().unwrap();
    let source = ColorSource::Icc(&profile);
    let half = convert(source, Layout::Gray8, false, &[128, 0]);
    assert_eq!(half, [188, 188, 188, 255, 0, 0, 0, 255]);
    // PNG decoders expand grey to RGB.
    let half = convert(source, Layout::Rgba8, false, &[128, 128, 128, 255]);
    assert_eq!(half, [188, 188, 188, 255]);
    let half = convert(source, Layout::Gray16, false, &0x8000u16.to_ne_bytes());
    assert_near(halves(&half)[0], [0.5, 0.5, 0.5, 1.0], 1e-3);
}

#[test]
fn deep_layouts_keep_their_precision() {
    let bytes =
        |values: &[u16]| -> Vec<u8> { values.iter().flat_map(|v| v.to_ne_bytes()).collect() };
    let half = Curve::SRGB.eval(0.5);
    let source = ColorSource::Srgb;

    let found = convert(
        source,
        Layout::Rgba16,
        true,
        &bytes(&[32768, 32768, 32768, 32768]),
    );
    assert_near(
        halves(&found)[0],
        [half / 2.0, half / 2.0, half / 2.0, 0.5],
        1e-3,
    );
    // Two neighbours of 16 bits that 8 bits cannot tell apart.
    let found = convert(source, Layout::Gray16, false, &bytes(&[30000, 30040]));
    let found = halves(&found);
    assert!(found[0][0] < found[1][0]);

    let word = 1023u32 | 512 << 10 | 3 << 30;
    let found = convert(cicp(9, 13), Layout::Rgb10A2, true, &word.to_ne_bytes());
    assert_near(
        halves(&found)[0],
        [1.0, Curve::SRGB.eval(512.0 / 1023.0), 0.0, 1.0],
        1e-3,
    );

    let linear = bytes(&[4.0, 0.25, -0.5, 1.0].map(half::from_f32));
    let found = convert(cicp(9, 8), Layout::Rgba16F, false, &linear);
    assert_near(halves(&found)[0], [4.0, 0.25, -0.5, 1.0], 1e-3);

    let found = convert(cicp(1, 8), Layout::GrayF32, false, &2.5f32.to_ne_bytes());
    assert_near(halves(&found)[0], [2.5, 2.5, 2.5, 1.0], 2e-3);
}

#[test]
fn hdr_curves_put_reference_white_at_one() {
    for (transfer, code) in [(16, 0.580_689f32), (18, 0.75)] {
        let code = (code * 65535.0).round() as u16;
        let from: Vec<u8> = [code; 4].iter().flat_map(|v| v.to_ne_bytes()).collect();
        let found = convert(cicp(9, transfer), Layout::Rgba16, false, &from);
        assert_near(halves(&found)[0], [1.0; 4], 5e-3);
        // At 8 bits the light above white needs floats too.
        let bytes = Converter::new(cicp(9, transfer), Layout::Rgba8, false).unwrap();
        assert_eq!(bytes.output(), Output::LinearF16);
    }
}

#[test]
fn narrow_range_is_stretched() {
    let source = ColorSource::Cicp {
        primaries: 1,
        transfer: 13,
        matrix: 0,
        full_range: false,
    };
    let found = convert(source, Layout::Gray8, false, &[16, 235, 5, 250]);
    let reds: Vec<u8> = found.iter().step_by(4).copied().collect();
    assert_eq!(reds, [0, 255, 0, 255]);
}

/// A profile whose table holds the same colours as the matrix of sRGB.
fn table_profile() -> Vec<u8> {
    let mut profile = ColorProfile::new_srgb();
    let colorants = [
        profile.red_colorant,
        profile.green_colorant,
        profile.blue_colorant,
    ];
    let mut clut = Vec::new();
    for corner in 0..8 {
        let part = |bit: u32| f64::from(corner >> bit & 1);
        let parts = [part(2), part(1), part(0)];
        let sum = |of: fn(&moxcms::Xyzd) -> f64| -> f64 {
            colorants
                .iter()
                .zip(parts)
                .map(|(c, part)| of(c) * part)
                .sum()
        };
        for value in [sum(|c| c.x), sum(|c| c.y), sum(|c| c.z)] {
            clut.push((value * 32768.0).round() as u16);
        }
    }
    let entries = 1024u16;
    let input = (0..entries).map(|i| {
        let x = f32::from(i) / f32::from(entries - 1);
        (Curve::SRGB.eval(x) * 65535.0).round() as u16
    });
    let input: Vec<u16> = input.collect();
    profile.cicp = None;
    profile.red_trc = None;
    profile.green_trc = None;
    profile.blue_trc = None;
    profile.lut_a_to_b_perceptual = Some(LutWarehouse::Lut(LutDataType {
        num_input_channels: 3,
        num_output_channels: 3,
        num_clut_grid_points: 2,
        matrix: Matrix3d::IDENTITY,
        num_input_table_entries: entries,
        num_output_table_entries: 2,
        input_table: LutStore::Store16([input.clone(), input.clone(), input].concat()),
        clut_table: LutStore::Store16(clut),
        output_table: LutStore::Store16([0, 65535].repeat(3)),
        lut_type: LutType::Lut16,
    }));
    profile.encode().unwrap()
}

#[test]
fn table_profiles_are_evaluated() {
    let profile = table_profile();
    let source = ColorSource::Icc(&profile);
    let converter = Converter::new(source, Layout::Rgba8, true).unwrap();
    assert_eq!(converter.output(), Output::LinearF16);
    // More than one block, and one that is not full.
    let patch = [200u8, 120, 60, 255];
    let found = halves(&convert(source, Layout::Rgba8, true, &patch.repeat(100)));
    assert_eq!(found.len(), 100);
    for [r, g, b, a] in [found[0], found[99]] {
        let found = shown([r, g, b]);
        let near = found.iter().zip(patch).all(|(a, b)| a.abs_diff(b) <= 2);
        assert!(near && a == 1.0, "{found:?} is not {patch:?}");
    }
}

#[test]
fn broken_and_foreign_profiles_are_errors() {
    let error = |bytes: &[u8]| Converter::new(ColorSource::Icc(bytes), Layout::Rgba8, false).err();
    assert!(matches!(error(&[]), Some(ColorError::Damaged(_))));
    assert!(matches!(error(&[7; 400]), Some(ColorError::Damaged(_))));
    let lab = ColorProfile::new_lab().encode().unwrap();
    assert!(error(&lab).is_some());
    assert!(matches!(
        Converter::new(cicp(10, 13), Layout::Rgba8, false),
        Err(ColorError::Unsupported(_))
    ));
}

#[test]
#[should_panic(expected = "do not fit")]
fn lengths_have_to_match() {
    let converter = Converter::new(ColorSource::Srgb, Layout::Rgba8, false).unwrap();
    converter.convert(&[0; 8], &mut [0; 4]);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// One changed byte must never panic, whatever the profile becomes.
    #[test]
    fn damaged_profiles_never_panic(at in 0usize..600, value: u8, with_table: bool) {
        let mut profile = if with_table {
            table_profile()
        } else {
            ColorProfile::new_adobe_rgb().encode().unwrap()
        };
        let at = at % profile.len();
        profile[at] = value;
        if let Ok(converter) = Converter::new(ColorSource::Icc(&profile), Layout::Rgba16, true) {
            converter.convert(&[0x5a; 80], &mut [0; 80]);
        }
    }

    #[test]
    fn premultiplied_bytes_stay_below_alpha(rgb: [u8; 3], alpha: u8) {
        let [r, g, b] = rgb;
        let found = convert(ColorSource::Srgb, Layout::Rgba8, true, &[r, g, b, alpha]);
        let limit = SrgbBytes::get().encode(f32::from(alpha) / 255.0);
        prop_assert_eq!(found[3], alpha);
        prop_assert!(found[..3].iter().all(|c| *c <= limit));
    }
}

#[test]
fn bright_light_keeps_its_steps() {
    assert_eq!(roll_off([0.8, 0.2, 0.0]), [0.8, 0.2, 0.0]);
    let levels = [0.8, 0.9, 1.0, 2.0, 4.0, 10.0, 49.0].map(|v| roll_off([v; 3])[0]);
    assert!(levels.is_sorted_by(|a, b| a < b), "{levels:?}");
    assert!(levels[6] < 1.0);
    let [r, g, _] = roll_off([4.0, 1.0, 1.0]);
    assert!(r > g && g > r / 4.0);
}

#[test]
fn only_pictures_with_light_above_white_are_hdr() {
    let cicp = |transfer| ColorSource::Cicp {
        primaries: 9,
        transfer,
        matrix: 0,
        full_range: true,
    };
    for (source, layout, is_hdr) in [
        (ColorSource::Srgb, Layout::Rgba8, false),
        (ColorSource::Srgb, Layout::Rgba16, false),
        (cicp(16), Layout::Rgba16, true),
        (cicp(18), Layout::Rgba8, true),
        (cicp(8), Layout::Rgba16F, true),
    ] {
        let converter = Converter::new(source, layout, false).unwrap();
        assert_eq!(converter.is_hdr(), is_hdr, "{source:?} {layout:?}");
    }
}
