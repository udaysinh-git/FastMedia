//! ICC profiles for files that describe their colours in another way.

use fm_color::Ink;
use fm_core::{ColorInfo, tune};

/// Larger profiles are not read. The largest printer profiles have about 4 MB.
pub const MAX_PROFILE: u64 = 8 << 20;

/// Whether a profile is for pixels of red, green and blue.
pub fn is_rgb(profile: &[u8]) -> bool {
    profile.get(16..20) == Some(b"RGB ")
}

/// Whether a profile is for pixels that only have brightness.
pub fn is_gray(profile: &[u8]) -> bool {
    profile.get(16..20) == Some(b"GRAY")
}

/// The conversion for pixels of ink. `None` when the profile is for something else, is damaged, or
/// when the user does not want profiles.
pub fn ink(profile: &[u8]) -> Option<Ink> {
    if profile.get(16..20) != Some(b"CMYK") || !tune::USE_PROFILES.is_on() {
        return None;
    }
    let ink = Ink::new(profile);
    ink.inspect_err(|error| tracing::warn!(%error, "no colours from the profile"))
        .ok()
}

/// CIE xy coordinates of the white point and of the three colours.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Primaries {
    pub white: [f64; 2],
    pub red: [f64; 2],
    pub green: [f64; 2],
    pub blue: [f64; 2],
}

const D65: [f64; 2] = [0.3127, 0.3290];

const SRGB: Primaries = Primaries {
    white: D65,
    red: [0.64, 0.33],
    green: [0.30, 0.60],
    blue: [0.15, 0.06],
};

const ADOBE_RGB: Primaries = Primaries {
    green: [0.21, 0.71],
    ..SRGB
};

/// D50 as the ICC standard rounds it.
const D50: [f64; 3] = [0.9642, 1.0, 0.8249];

#[derive(Copy, Clone)]
enum Curve {
    Srgb,
    /// The exponent that gives linear light.
    Gamma(f64),
}

/// The colours of a photo taken in the Adobe RGB mode of a camera.
pub fn adobe_rgb() -> Option<ColorInfo> {
    matrix_profile(&ADOBE_RGB, Curve::Gamma(563.0 / 256.0)).map(ColorInfo::icc)
}

/// The colours that the `gAMA` and `cHRM` chunks of a PNG give. `gamma` is the exponent of the
/// encoding, about 1/2.2. Returns `None` when the numbers make no sense.
pub fn from_png(gamma: Option<f64>, primaries: Option<Primaries>) -> Option<ColorInfo> {
    let curve = match gamma {
        // Programs write 1/2.2 when they mean sRGB.
        None => Curve::Srgb,
        Some(gamma) if (gamma - 1.0 / 2.2).abs() < 0.005 => Curve::Srgb,
        Some(gamma) if (0.1..=10.0).contains(&gamma) => Curve::Gamma(1.0 / gamma),
        Some(_) => return None,
    };
    let primaries = primaries.unwrap_or(SRGB);
    if matches!(curve, Curve::Srgb) && primaries.is_near(&SRGB) {
        return Some(ColorInfo::Srgb);
    }
    matrix_profile(&primaries, curve).map(ColorInfo::icc)
}

impl Primaries {
    fn points(&self) -> [[f64; 2]; 4] {
        [self.white, self.red, self.green, self.blue]
    }

    fn is_near(&self, other: &Self) -> bool {
        let (a, b) = (self.points(), other.points());
        let mut pairs = a.as_flattened().iter().zip(b.as_flattened());
        pairs.all(|(a, b)| (a - b).abs() < 0.002)
    }

    /// The colours as XYZ relative to D50, one row per colour.
    fn colorants(&self) -> Option<[[f64; 3]; 3]> {
        if self.points().iter().any(|[_, y]| *y <= 0.0) {
            return None;
        }
        let xyz = |[x, y]: [f64; 2]| [x / y, 1.0, (1.0 - x - y) / y];
        let white = xyz(self.white);
        let colors = [self.red, self.green, self.blue].map(xyz);
        // The colours have to add up to the white point.
        let shares = solve(colors, white)?;

        // Bradford adaptation from the white point to D50.
        const BRADFORD: [[f64; 3]; 3] = [
            [0.8951, 0.2664, -0.1614],
            [-0.7502, 1.7135, 0.0367],
            [0.0389, -0.0685, 1.0296],
        ];
        let (from, to) = (apply(BRADFORD, white), apply(BRADFORD, D50));
        let back = transpose(BRADFORD);
        let mut adapted = [[0.0; 3]; 3];
        for ((adapted, color), share) in adapted.iter_mut().zip(colors).zip(shares) {
            let cone = apply(BRADFORD, color.map(|v| v * share));
            let cone = [0, 1, 2].map(|i| cone[i] * to[i] / from[i]);
            *adapted = solve(back, cone)?;
        }
        let sane = |v: &f64| v.is_finite() && v.abs() < 4.0;
        adapted.as_flattened().iter().all(sane).then_some(adapted)
    }
}

fn apply(rows: [[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
    rows.map(|row| row[0] * v[0] + row[1] * v[1] + row[2] * v[2])
}

fn transpose(m: [[f64; 3]; 3]) -> [[f64; 3]; 3] {
    [0, 1, 2].map(|column| m.map(|row| row[column]))
}

/// Finds the factors with which the three columns add up to `sum`, by Cramer's rule.
fn solve(columns: [[f64; 3]; 3], sum: [f64; 3]) -> Option<[f64; 3]> {
    let determinant = |[a, b, c]: [[f64; 3]; 3]| {
        a[0] * (b[1] * c[2] - b[2] * c[1]) - b[0] * (a[1] * c[2] - a[2] * c[1])
            + c[0] * (a[1] * b[2] - a[2] * b[1])
    };
    let whole = determinant(columns);
    if whole.abs() < 1e-9 {
        return None;
    }
    let mut factors = [0.0; 3];
    for (index, factor) in factors.iter_mut().enumerate() {
        let mut replaced = columns;
        replaced[index] = sum;
        *factor = determinant(replaced) / whole;
    }
    Some(factors)
}

/// A display profile of ICC version 4.
fn matrix_profile(primaries: &Primaries, curve: Curve) -> Option<Vec<u8>> {
    let [red, green, blue] = primaries.colorants()?;
    let curve = curve_tag(curve);
    let tags: [(&[u8; 4], Vec<u8>); 9] = [
        (b"desc", text_tag("FastMedia RGB")),
        (b"cprt", text_tag("CC0")),
        (b"wtpt", xyz_tag(D50)),
        (b"rXYZ", xyz_tag(red)),
        (b"gXYZ", xyz_tag(green)),
        (b"bXYZ", xyz_tag(blue)),
        (b"rTRC", curve.clone()),
        (b"gTRC", curve.clone()),
        (b"bTRC", curve),
    ];

    const HEADER: usize = 128;
    let mut table = (tags.len() as u32).to_be_bytes().to_vec();
    let mut data = Vec::new();
    let data_start = HEADER + 4 + tags.len() * 12;
    for (name, tag) in &tags {
        table.extend(*name);
        table.extend(((data_start + data.len()) as u32).to_be_bytes());
        table.extend((tag.len() as u32).to_be_bytes());
        data.extend(tag);
        data.resize(data.len().next_multiple_of(4), 0);
    }

    let mut profile = vec![0; HEADER];
    let size = (data_start + data.len()) as u32;
    let mut put = |at: usize, bytes: &[u8]| profile[at..at + bytes.len()].copy_from_slice(bytes);
    put(0, &size.to_be_bytes());
    put(8, &[4, 0x30, 0, 0]);
    put(12, b"mntrRGB XYZ ");
    // The date may not be zero.
    put(24, &[0x07, 0xea, 0, 1, 0, 1]);
    put(36, b"acsp");
    put(68, &xyz_tag(D50)[8..]);
    profile.extend(table);
    profile.extend(data);
    Some(profile)
}

fn fixed(value: f64) -> [u8; 4] {
    ((value * 65536.0).round() as i32).to_be_bytes()
}

fn xyz_tag(xyz: [f64; 3]) -> Vec<u8> {
    let mut tag = b"XYZ \0\0\0\0".to_vec();
    tag.extend(xyz.map(fixed).as_flattened());
    tag
}

fn curve_tag(curve: Curve) -> Vec<u8> {
    let mut tag = b"para\0\0\0\0".to_vec();
    match curve {
        Curve::Gamma(gamma) => {
            tag.extend([0; 4]);
            tag.extend(fixed(gamma));
        }
        Curve::Srgb => {
            tag.extend([0, 3, 0, 0]);
            let values = [2.4, 1.0 / 1.055, 0.055 / 1.055, 1.0 / 12.92, 0.04045];
            tag.extend(values.map(fixed).as_flattened());
        }
    }
    tag
}

fn text_tag(text: &str) -> Vec<u8> {
    let mut tag = b"mluc\0\0\0\0\0\0\0\x01\0\0\0\x0cenUS".to_vec();
    tag.extend((text.len() as u32 * 2).to_be_bytes());
    tag.extend([0, 0, 0, 28]);
    tag.extend(text.encode_utf16().flat_map(u16::to_be_bytes));
    tag
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A small profile for print: paper is white, cyan is blue, and all other inks are black.
    pub fn cmyk_profile() -> Vec<u8> {
        const TAG: usize = 128 + 4 + 12;
        let mut table = b"mft1\0\0\0\0\x04\x03\x02\0".to_vec();
        table.extend(
            [1, 0, 0, 0, 1, 0, 0, 0, 1]
                .map(|v| fixed(f64::from(v)))
                .as_flattened(),
        );
        let straight: Vec<u8> = (0..=255).collect();
        (0..4).for_each(|_| table.extend(&straight));
        for corner in 0..16 {
            // The first ink changes slowest.
            table.extend(match corner {
                0 => [255, 128, 128],
                8 => [120, 128, 68],
                _ => [0, 128, 128],
            });
        }
        (0..3).for_each(|_| table.extend(&straight));
        let mut profile = vec![0; TAG];
        let mut put =
            |at: usize, bytes: &[u8]| profile[at..at + bytes.len()].copy_from_slice(bytes);
        put(0, &((TAG + table.len()) as u32).to_be_bytes());
        put(8, &[2, 0x40, 0, 0]);
        put(12, b"prtrCMYKLab ");
        put(24, &[0x07, 0xea, 0, 1, 0, 1]);
        put(36, b"acsp");
        put(68, &xyz_tag(D50)[8..]);
        put(128, &1_u32.to_be_bytes());
        put(132, b"A2B0");
        put(136, &(TAG as u32).to_be_bytes());
        put(140, &(table.len() as u32).to_be_bytes());
        profile.extend(table);
        profile
    }

    #[test]
    fn inks_get_the_colours_of_their_profile() {
        let ink = ink(&cmyk_profile()).unwrap();
        let mut pixels = [[0.0; 4], [1.0, 0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0]];
        ink.convert(&mut pixels);
        let [white, cyan, black] = pixels;
        assert!(white.iter().all(|v| *v > 0.97), "{white:?}");
        assert!(cyan[2] > cyan[0] + 0.2, "{cyan:?}");
        assert!(black[..3].iter().all(|v| *v < 0.05), "{black:?}");
    }

    #[test]
    fn colorants_match_the_published_ones() {
        // From the ICC profile of sRGB and the Adobe RGB (1998) specification.
        for (primaries, red, green) in [
            (SRGB, [0.4361, 0.2225, 0.0139], [0.3851, 0.7169, 0.0971]),
            (
                ADOBE_RGB,
                [0.60974, 0.31111, 0.01947],
                [0.20528, 0.62567, 0.06087],
            ),
        ] {
            let found = primaries.colorants().unwrap();
            for (found, expected) in found.iter().zip([red, green]) {
                for (a, b) in found.iter().zip(expected) {
                    assert!((a - b).abs() < 0.0006, "{found:?} is not {expected:?}");
                }
            }
            for (i, white) in D50.iter().enumerate() {
                let sum: f64 = found.iter().map(|color| color[i]).sum();
                assert!((sum - white).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn tags_lie_inside_the_profile() {
        let Some(ColorInfo::Icc { profile, .. }) = adobe_rgb() else {
            panic!("no profile");
        };
        let number = |at: usize| u32::from_be_bytes(*profile[at..].first_chunk().unwrap()) as usize;
        assert_eq!(number(0), profile.len());
        for tag in 0..number(128) {
            let (start, len) = (number(136 + tag * 12), number(140 + tag * 12));
            assert!(start % 4 == 0 && start + len <= profile.len());
            assert_eq!(profile[start + 4..start + 8], [0; 4]);
        }
    }

    #[test]
    fn png_values_are_understood() {
        let from = |gamma, primaries| from_png(gamma, primaries);
        assert_eq!(from(Some(0.45455), None), Some(ColorInfo::Srgb));
        assert_eq!(from(Some(0.45455), Some(SRGB)), Some(ColorInfo::Srgb));
        assert!(matches!(from(Some(1.0), None), Some(ColorInfo::Icc { .. })));
        let wide = from(None, Some(ADOBE_RGB));
        assert!(matches!(wide, Some(ColorInfo::Icc { .. })));
        assert_eq!(from(Some(0.0), None), None);
        let flat = Primaries {
            green: SRGB.red,
            ..SRGB
        };
        assert_eq!(from(None, Some(flat)), None);
    }
}
