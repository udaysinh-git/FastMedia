//! HDR to sRGB, for thumbnails and for films that go through main memory.

use std::thread;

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
            let [r, g, b] = on_screen([channel(0), channel(2), channel(4)]).map(encoded);
            *to = [r, g, b, 255];
        }
    }
}

/// Light in BT.2020 as light in BT.709 that a screen for SDR can show.
fn on_screen([r, g, b]: [f32; 3]) -> [f32; 3] {
    // All three by the same factor, which keeps the hue.
    let most = r.max(g).max(b);
    let factor = if most > KNEE {
        let over = (most - KNEE) / (1.0 - KNEE);
        (KNEE + (1.0 - KNEE) * over / (1.0 + over)) / most
    } else {
        1.0
    };
    let [r, g, b] = [r * factor, g * factor, b * factor];
    [
        1.6605 * r - 0.5876 * g - 0.0728 * b,
        -0.1246 * r + 1.1329 * g - 0.0083 * b,
        -0.0182 * r - 0.1006 * g + 1.1187 * b,
    ]
}

/// The same for whole frames, where each value has 8 bits.
pub(crate) struct FrameMapper {
    pub curve: Curve,
    light: [f32; 256],
    encoded: Vec<u8>,
}

impl FrameMapper {
    /// One thread is enough for fewer bytes.
    const SMALL: usize = 1 << 20;
    const THREADS: usize = 4;

    pub fn new(curve: Curve) -> Self {
        let last = (STEPS - 1) as f32;
        Self {
            curve,
            light: std::array::from_fn(|value| curve.light(value as f32 / 255.0)),
            encoded: (0..STEPS).map(|step| encoded(step as f32 / last)).collect(),
        }
    }

    /// `pixels` are RGBA. Rows do not matter.
    pub fn map(&self, pixels: &mut [u8]) {
        if pixels.len() <= Self::SMALL {
            return self.map_part(pixels);
        }
        let part = pixels.len().div_ceil(Self::THREADS).next_multiple_of(4);
        thread::scope(|scope| {
            for part in pixels.chunks_mut(part) {
                scope.spawn(|| self.map_part(part));
            }
        });
    }

    fn map_part(&self, pixels: &mut [u8]) {
        let last = (STEPS - 1) as f32;
        for pixel in pixels.as_chunks_mut::<4>().0 {
            let [r, g, b, _] = *pixel;
            let light = [r, g, b].map(|value| self.light[usize::from(value)]);
            let [r, g, b] = on_screen(light).map(|light| {
                // A cast keeps the sum between both ends.
                let step = (light * last + 0.5) as usize;
                self.encoded[step.min(STEPS - 1)]
            });
            *pixel = [r, g, b, 255];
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
    fn frames_look_like_thumbnails() {
        for curve in [Curve::Pq, Curve::Hlg] {
            // More than one thread takes.
            let count = FrameMapper::SMALL / 4 + 1000;
            let values = (0..count).map(|at| [at, at / 7, at / 1000].map(|value| value as u8));
            let values: Vec<[u8; 3]> = values.collect();
            let mut frame: Vec<u8> = { values.iter() }
                .flat_map(|[r, g, b]| [*r, *g, *b, 0])
                .collect();
            FrameMapper::new(curve).map(&mut frame);
            let wide = |value: u8| u16::from_le_bytes([value, value]).to_le_bytes();
            let deep: Vec<u8> = { values.iter() }
                .flat_map(|[r, g, b]| [wide(*r), wide(*g), wide(*b), [255; 2]].concat())
                .collect();
            let mut thumb = vec![0; frame.len()];
            Mapper::new(curve).map(&deep, &mut thumb);
            let most = frame.iter().zip(&thumb).map(|(a, b)| a.abs_diff(*b)).max();
            assert!(most.is_some_and(|most| most <= 4), "{curve:?} {most:?}");
        }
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
