use std::sync::{Arc, LazyLock};

/// Encoded values to linear light, where 1.0 is SDR white.
#[derive(Clone, Debug, PartialEq)]
pub enum Curve {
    /// `(a * x + b) ^ g + e` from `d` on, `c * x + f` below. Values above 1 go on the same way.
    Power {
        g: f32,
        a: f32,
        b: f32,
        c: f32,
        d: f32,
        e: f32,
        f: f32,
    },
    /// Evenly spaced points, at least two.
    Table(Arc<[f32]>),
    /// SMPTE ST 2084 with SDR white at 203 nits.
    Pq,
    /// The scene light of ARIB STD-B67, 0 to 1. The system gamma comes after the matrix.
    Hlg,
}

impl Curve {
    pub const LINEAR: Self = Self::gamma(1.0);
    pub const SRGB: Self = Self::with_toe(2.4, 0.055, 12.92, 0.040_45);
    pub const BT709: Self = Self::with_toe(1.0 / 0.45, 0.099_296_83, 4.5, 0.081_242_86);
    pub const SMPTE240: Self = Self::with_toe(1.0 / 0.45, 0.1115, 4.0, 0.0912);

    pub const fn gamma(g: f32) -> Self {
        Self::Power {
            g,
            a: 1.0,
            b: 0.0,
            c: 0.0,
            d: 0.0,
            e: 0.0,
            f: 0.0,
        }
    }

    /// The usual form of a video curve: `x / slope` below `d`, `((x + offset) / (1 + offset)) ^ g`
    /// from there.
    const fn with_toe(g: f32, offset: f32, slope: f32, d: f32) -> Self {
        Self::Power {
            g,
            a: 1.0 / (1.0 + offset),
            b: offset / (1.0 + offset),
            c: 1.0 / slope,
            d,
            e: 0.0,
            f: 0.0,
        }
    }

    /// White is this many powers of ten brighter than the darkest value above black.
    pub fn logarithm(decades: f32) -> Self {
        const STEPS: usize = 4096;
        let light = |i: usize| match i {
            0 => 0.0,
            _ => 10_f32.powf((i as f32 / STEPS as f32 - 1.0) * decades),
        };
        Self::Table((0..=STEPS).map(light).collect())
    }

    /// Parameters in the order and number of the ICC type `para`.
    pub fn parametric(parameters: &[f32]) -> Option<Self> {
        let (g, a, b, c, d, e, f) = match *parameters {
            [g] => return Some(Self::gamma(g)),
            [g, a, b] => (g, a, b, 0.0, -b / a, 0.0, 0.0),
            [g, a, b, c] => (g, a, b, 0.0, -b / a, c, c),
            [g, a, b, c, d] => (g, a, b, c, d, 0.0, 0.0),
            [g, a, b, c, d, e, f] => (g, a, b, c, d, e, f),
            _ => return None,
        };
        let known = [g, a, b, c, d, e, f].iter().all(|v| v.is_finite());
        known.then_some(Self::Power {
            g,
            a,
            b,
            c,
            d,
            e,
            f,
        })
    }

    /// Below 0 the curve is mirrored, which keeps colours outside the primaries of a float file.
    pub fn eval(&self, x: f32) -> f32 {
        if x < 0.0 {
            return -self.eval(-x);
        }
        match self {
            Self::Power {
                g,
                a,
                b,
                c,
                d,
                e,
                f,
            } => {
                if x < *d {
                    c * x + f
                } else {
                    (a * x + b).max(0.0).powf(*g) + e
                }
            }
            Self::Table(points) => {
                let last = points.len() - 1;
                let at = x.min(1.0) * last as f32;
                let low = (at as usize).min(last);
                let high = (low + 1).min(last);
                points[low] + (points[high] - points[low]) * (at - low as f32)
            }
            Self::Pq => {
                let p = x.min(1.0).powf(1.0 / 78.843_75);
                let light = (p - 0.835_937_5).max(0.0) / (18.851_562 - 18.6875 * p);
                light.powf(1.0 / 0.159_301_76) * (10_000.0 / 203.0)
            }
            Self::Hlg => {
                let x = x.min(1.0);
                if x <= 0.5 {
                    x * x / 3.0
                } else {
                    (((x - 0.559_910_7) / 0.178_832_77).exp() + 0.284_668_92) / 12.0
                }
            }
        }
    }
}

/// Every 8 bit value of the sRGB curve for 65536 steps of linear light. The steps are fine enough
/// that each 8 bit value comes back unchanged.
static SRGB_BYTES: LazyLock<Box<[u8]>> = LazyLock::new(|| {
    let encode = |step: u32| {
        let c = step as f32 / 65535.0;
        let encoded = if c <= 0.003_130_8 {
            c * 12.92
        } else {
            1.055 * c.powf(1.0 / 2.4) - 0.055
        };
        (encoded * 255.0).round() as u8
    };
    (0..=65535).map(encode).collect()
});

/// Encodes linear light with the sRGB curve in 8 bits.
#[derive(Clone, Copy)]
pub struct SrgbBytes(&'static [u8]);

impl SrgbBytes {
    pub fn get() -> Self {
        Self(&SRGB_BYTES)
    }

    pub fn encode(self, linear: f32) -> u8 {
        // The cast saturates and turns what is not a number into 0.
        self.0[usize::from((linear * 65535.0 + 0.5) as u16)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-4 * b.abs().max(1.0)
    }

    #[test]
    fn curves_meet_published_points() {
        for (curve, x, y) in [
            (Curve::SRGB, 0.5, 0.214_041),
            (Curve::SRGB, 0.04, 0.003_095_98),
            (Curve::BT709, 0.5, 0.259_719),
            (Curve::LINEAR, 0.25, 0.25),
            (Curve::logarithm(2.0), 0.5, 0.1),
            (Curve::logarithm(2.0), 1.0, 1.0),
            (Curve::logarithm(2.0), 0.0, 0.0),
            // BT.2408: 58% PQ is 203 nits, and 100% is 10,000 nits.
            (Curve::Pq, 0.580_689, 1.0),
            (Curve::Pq, 1.0, 49.261_08),
            (Curve::Pq, 0.0, 0.0),
            (Curve::Hlg, 0.5, 1.0 / 12.0),
            (Curve::Hlg, 1.0, 1.0),
            // BT.2408: reference white of HLG at 75%.
            (Curve::Hlg, 0.75, 0.264_96),
        ] {
            let found = curve.eval(x);
            assert!(near(found, y), "{curve:?} at {x} is {found}, not {y}");
        }
        assert!(near(Curve::SRGB.eval(-0.5), -0.214_041));
        for curve in [Curve::SRGB, Curve::BT709, Curve::SMPTE240, Curve::Hlg] {
            assert!(near(curve.eval(1.0), 1.0), "{curve:?}");
        }
    }

    #[test]
    fn tables_are_interpolated_and_end_at_their_points() {
        let table = Curve::Table([0.0, 0.1, 1.0].into());
        for (x, y) in [
            (0.0, 0.0),
            (0.25, 0.05),
            (0.75, 0.55),
            (1.0, 1.0),
            (7.0, 1.0),
        ] {
            assert!(near(table.eval(x), y));
        }
    }

    #[test]
    fn eight_bits_survive_linear_light() {
        let bytes = SrgbBytes::get();
        for value in 0..=255u8 {
            let linear = Curve::SRGB.eval(f32::from(value) / 255.0);
            assert_eq!(bytes.encode(linear), value);
        }
        assert_eq!([-1.0, 3.0, f32::NAN].map(|v| bytes.encode(v)), [0, 255, 0]);
    }
}
