//! Matrices and the display encoding on the CPU, for clear colours and plain fills.
//! `display.wgsl` holds the same maths for pictures.

use crate::uniform::UniformWords;

/// Column-major, as WGSL and glam store it.
pub type Mat3 = [[f32; 3]; 3];

/// For pictures that already use the working primaries.
pub const REC2020: Mat3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

pub const SRGB_TO_REC2020: Mat3 = [
    [0.6274039, 0.0690973, 0.0163914],
    [0.329283, 0.9195404, 0.0880133],
    [0.0433131, 0.0113623, 0.8955953],
];

pub const P3_TO_REC2020: Mat3 = [
    [0.753833, 0.0457438, -0.0012103],
    [0.1985974, 0.9417772, 0.0176017],
    [0.0475696, 0.0124789, 0.9836086],
];

pub const REC2020_TO_SRGB: Mat3 = [
    [1.660491, -0.1245505, -0.0181508],
    [-0.5876411, 1.1328999, -0.1005789],
    [-0.0728499, -0.0083494, 1.1187297],
];

pub const REC2020_TO_P3: Mat3 = [
    [1.3435783, -0.0652975, 0.0028218],
    [-0.2821797, 1.0757879, -0.0195985],
    [-0.0613986, -0.0104905, 1.0167767],
];

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Encoding {
    SrgbCurve,
    /// Linear values. `sdr_white` is the value of SDR white, 1.0 is 80 nits on Windows.
    Linear {
        sdr_white: f32,
    },
}

/// How linear Rec.2020 becomes the values of a surface.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DisplayTransform {
    pub to_display: Mat3,
    pub encoding: Encoding,
}

impl DisplayTransform {
    pub const SRGB: Self = Self {
        to_display: REC2020_TO_SRGB,
        encoding: Encoding::SrgbCurve,
    };
    pub const DISPLAY_P3: Self = Self {
        to_display: REC2020_TO_P3,
        encoding: Encoding::SrgbCurve,
    };

    pub const fn sc_rgb(sdr_white: f32) -> Self {
        Self {
            to_display: REC2020_TO_SRGB,
            encoding: Encoding::Linear { sdr_white },
        }
    }

    /// Size of [`DisplayTransform::uniform`] in bytes.
    pub const UNIFORM_BYTES: usize = 64;

    /// The contents of `Display` in the shared shader source `display`.
    pub fn uniform(&self) -> [u32; Self::UNIFORM_BYTES / 4] {
        let (mode, sdr_scale) = match self.encoding {
            Encoding::SrgbCurve => (0, 1.0),
            Encoding::Linear { sdr_white } => (1, sdr_white),
        };
        UniformWords::new()
            .matrix(&self.to_display)
            .int(mode)
            .floats(&[sdr_scale])
            .finish()
    }

    /// Converts an opaque 8-bit sRGB colour of the interface to a value for this surface.
    pub fn encode_srgb8(&self, rgb: [u8; 3]) -> [f32; 4] {
        let linear = rgb.map(|c| srgb_decode(f32::from(c) / 255.0));
        let display = mul(&self.to_display, mul(&SRGB_TO_REC2020, linear));
        let [r, g, b] = match self.encoding {
            Encoding::SrgbCurve => display.map(|c| srgb_encode(c.clamp(0.0, 1.0))),
            Encoding::Linear { sdr_white } => display.map(|c| c * sdr_white),
        };
        [r, g, b, 1.0]
    }
}

fn mul(m: &Mat3, v: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|row| m[0][row] * v[0] + m[1][row] * v[1] + m[2][row] * v[2])
}

fn srgb_decode(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn srgb_encode(c: f32) -> f32 {
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matrices_are_inverse_pairs() {
        let pairs = [
            (&SRGB_TO_REC2020, &REC2020_TO_SRGB),
            (&P3_TO_REC2020, &REC2020_TO_P3),
        ];
        for (forward, back) in pairs {
            for axis in REC2020 {
                let there_and_back = mul(back, mul(forward, axis));
                for (a, b) in there_and_back.iter().zip(axis) {
                    assert!((a - b).abs() < 1e-5, "{there_and_back:?}");
                }
            }
        }
    }

    #[test]
    fn every_grey_level_survives_an_srgb_surface() {
        for level in 0..=255u8 {
            let [r, g, b, a] = DisplayTransform::SRGB.encode_srgb8([level, 255 - level, 128]);
            let bytes = [r, g, b].map(|c| (c * 255.0).round() as u8);
            assert_eq!(bytes, [level, 255 - level, 128]);
            assert_eq!(a, 1.0);
        }
    }

    #[test]
    fn white_scales_to_the_sdr_white_of_an_hdr_surface() {
        for c in &DisplayTransform::sc_rgb(2.5).encode_srgb8([255; 3])[..3] {
            assert!((c - 2.5).abs() < 1e-4);
        }
    }
}
