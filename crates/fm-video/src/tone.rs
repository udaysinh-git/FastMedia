//! HDR to sRGB, for pictures as small as thumbnails.

/// Brightness of white in the parts of a film that are not highlights, ITU-R BT.2408.
const WHITE: f32 = 203.0;
/// Brighter values are pressed together between this and full white.
const KNEE: f32 = 0.6;
const STEPS: usize = 4096;

/// How the film stores brightness.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Curve {
    Pq,
    Hlg,
}

impl Curve {
    /// By the number in H.273. `None` for SDR.
    pub fn from_number(number: i32) -> Option<Self> {
        match number {
            16 => Some(Self::Pq),
            18 => Some(Self::Hlg),
            _ => None,
        }
    }

    /// Light in relation to [`WHITE`].
    fn light(self, value: f32) -> f32 {
        match self {
            Self::Pq => {
                let root = value.powf(1.0 / 78.84375);
                let light = (root - 0.8359375).max(0.0) / (18.851_563 - 18.6875 * root);
                light.powf(1.0 / 0.159_301_76) * 10_000.0 / WHITE
            }
            Self::Hlg => {
                let light = if value <= 0.5 {
                    value * value / 3.0
                } else {
                    (((value - 0.559_910_7) / 0.178_832_77).exp() + 0.284_668_92) / 12.0
                };
                // On a screen with 1000 nits. The exponent belongs on the luminance, which makes
                // little difference here.
                light.powf(1.2) * 1000.0 / WHITE
            }
        }
    }
}

pub(crate) struct Mapper {
    light: Vec<f32>,
}

impl Mapper {
    pub fn new(curve: Curve) -> Self {
        let last = (STEPS - 1) as f32;
        let light = (0..STEPS).map(|step| curve.light(step as f32 / last));
        Self {
            light: light.collect(),
        }
    }

    /// From RGBA with 16 bits, little endian, in BT.2020 to RGBA with 8 bits in sRGB.
    pub fn map(&self, from: &[u8], to: &mut [u8]) {
        let (from, _) = from.as_chunks::<8>();
        let (to, _) = to.as_chunks_mut::<4>();
        for (from, to) in from.iter().zip(to) {
            let channel = |at: usize| {
                let value = u16::from_le_bytes([from[at], from[at + 1]]);
                self.light[(usize::from(value) * STEPS) >> 16]
            };
            let [r, g, b] = [channel(0), channel(2), channel(4)];
            // All three by the same factor, which keeps the hue.
            let most = r.max(g).max(b);
            let factor = if most > KNEE {
                let over = (most - KNEE) / (1.0 - KNEE);
                (KNEE + (1.0 - KNEE) * over / (1.0 + over)) / most
            } else {
                1.0
            };
            let [r, g, b] = [r * factor, g * factor, b * factor];
            // BT.2020 to BT.709.
            let r709 = 1.6605 * r - 0.5876 * g - 0.0728 * b;
            let g709 = -0.1246 * r + 1.1329 * g - 0.0083 * b;
            let b709 = -0.0182 * r - 0.1006 * g + 1.1187 * b;
            *to = [encoded(r709), encoded(g709), encoded(b709), 255];
        }
    }
}

fn encoded(light: f32) -> u8 {
    let light = light.clamp(0.0, 1.0);
    let value = if light <= 0.003_130_8 {
        light * 12.92
    } else {
        1.055 * light.powf(1.0 / 2.4) - 0.055
    };
    (value * 255.0).round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gray(curve: Curve, value: f32) -> [u8; 4] {
        let value = ((value * 65535.0) as u16).to_le_bytes();
        let from = [value, value, value, [255; 2]].concat();
        let mut to = [0; 4];
        Mapper::new(curve).map(&from, &mut to);
        to
    }

    #[test]
    fn brightness_is_plausible() {
        for curve in [Curve::Pq, Curve::Hlg] {
            assert_eq!(gray(curve, 0.0), [0, 0, 0, 255]);
            let steps = [0.2, 0.4, 0.58, 0.75, 1.0].map(|value| gray(curve, value));
            assert!(steps.is_sorted(), "{curve:?} {steps:?}");
            assert!(steps[4][0] > 240, "{curve:?} {steps:?}");
            for [r, g, b, _] in steps {
                assert!(r.abs_diff(g) < 3 && g.abs_diff(b) < 3, "{r} {g} {b}");
            }
        }
        // 58% of PQ is the white of SDR, which leaves room for highlights.
        let white = gray(Curve::Pq, 0.58)[0];
        assert!((210..245).contains(&white), "{white}");
    }

    #[test]
    fn only_hdr_has_a_curve() {
        assert_eq!(Curve::from_number(16), Some(Curve::Pq));
        assert_eq!(Curve::from_number(18), Some(Curve::Hlg));
        for number in [0, 1, 2, 13, 14] {
            assert_eq!(Curve::from_number(number), None);
        }
    }
}
