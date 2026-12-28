use std::fmt;
use std::sync::Arc;

use moxcms::TransformF32Executor;

use crate::curve::{Curve, SrgbBytes};
use crate::half;
use crate::source::{self, Conversion};

/// Column by column, as WGSL, glam and `fm-gpu` store it.
pub type Mat3 = [[f32; 3]; 3];

/// What the values of a picture mean.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum ColorSource<'a> {
    Srgb,
    DisplayP3,
    /// An ICC profile as it is stored in the file.
    Icc(&'a [u8]),
    /// Code points of ITU-T H.273.
    Cicp {
        primaries: u8,
        transfer: u8,
        matrix: u8,
        full_range: bool,
    },
}

/// How a source pixel is stored. Channels of 16 and 32 bits are in the byte order of the machine.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum Layout {
    Rgba8,
    Rgb10A2,
    Rgba16,
    Rgba16F,
    Gray8,
    Gray16,
    GrayF32,
}

impl Layout {
    const fn bytes(self) -> usize {
        match self {
            Self::Gray8 => 1,
            Self::Gray16 => 2,
            Self::Rgba8 | Self::Rgb10A2 | Self::GrayF32 => 4,
            Self::Rgba16 | Self::Rgba16F => 8,
        }
    }

    const fn is_gray(self) -> bool {
        matches!(self, Self::Gray8 | Self::Gray16 | Self::GrayF32)
    }
}

/// How a converted pixel is stored, always as RGBA.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum Output {
    /// 8 bits with the sRGB curve in the primaries of the source, 4 bytes.
    Srgb8,
    /// Linear half floats in Rec.2020, 8 bytes.
    LinearF16,
}

impl Output {
    const fn bytes(self) -> usize {
        match self {
            Self::Srgb8 => 4,
            Self::LinearF16 => 8,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum ColorError {
    /// The caller goes on with [`ColorSource::Srgb`] and tells the user.
    #[error("the colour profile is damaged: {0}")]
    Damaged(String),
    #[error("the colour profile is not supported: {0}")]
    Unsupported(String),
}

/// Turns rows of a picture into rows of a texture. Build it once per picture. Threads can share it.
///
/// Matrix profiles at 8 bits keep their primaries: the CPU changes only the curve and the shader
/// applies [`Converter::to_working`]. All other sources become [`Output::LinearF16`].
#[derive(Clone, Debug)]
pub struct Converter {
    layout: Layout,
    /// The source has an alpha channel to multiply with.
    alpha: bool,
    to_working: Mat3,
    is_hdr: bool,
    work: Work,
}

#[derive(Clone)]
enum Work {
    /// 8 bits in and out.
    Bytes {
        /// `None` when the source uses the sRGB curve already.
        curves: Option<Arc<[[u8; 256]; 3]>>,
        /// Linear light of each value, to multiply with alpha.
        linear: Arc<[[f32; 256]; 3]>,
        srgb: SrgbBytes,
    },
    /// Anything to linear Rec.2020.
    Linear { values: Values, step: Step },
}

/// The first part of a conversion, channel by channel.
#[derive(Clone)]
enum Values {
    /// The result for each value that a sample can have.
    Tables([Arc<[f32]>; 3]),
    /// For samples of 32 bits.
    Curves(Arc<[Curve; 3]>),
}

/// The second part, with all channels together.
#[derive(Clone)]
enum Step {
    Matrix(Mat3),
    /// Matrix, then the system gamma of HLG for a display of 1000 nits.
    Hlg(Mat3),
    /// The table turns the encoded result into linear light.
    Lut(Arc<TransformF32Executor>, Arc<[f32]>),
}

/// Pixels that go through [`Step`] together. Small enough for the stack.
const BLOCK: usize = 64;

const IDENTITY: Mat3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

impl Converter {
    /// `straight_alpha` says that the source has an alpha channel to multiply with. The conversion
    /// does that in linear light. Without it the alpha of the result is 1.
    pub fn new(
        source: ColorSource<'_>,
        layout: Layout,
        straight_alpha: bool,
    ) -> Result<Self, ColorError> {
        let (conversion, full_range) = source::read(source)?;
        let alpha = straight_alpha && !layout.is_gray();
        // Tables end at white, and floats go on above it.
        let is_float = matches!(layout, Layout::Rgba16F | Layout::GrayF32);
        let mut is_hdr = is_float;
        let (curves, step) = match conversion {
            Conversion::Matrix { curves, matrix } => {
                is_hdr |= curves.iter().any(|c| matches!(c, Curve::Pq | Curve::Hlg));
                if matches!(layout, Layout::Rgba8 | Layout::Gray8) && !is_hdr {
                    return Ok(Self {
                        layout,
                        alpha,
                        to_working: matrix,
                        is_hdr: false,
                        work: Work::bytes(&curves, full_range),
                    });
                }
                let step = if curves[0] == Curve::Hlg {
                    Step::Hlg(matrix)
                } else {
                    Step::Matrix(matrix)
                };
                (curves, step)
            }
            Conversion::Lut(transform) => {
                is_hdr = false;
                let decode = table(&Curve::SRGB, Layout::Gray16, true);
                let unchanged = [Curve::LINEAR, Curve::LINEAR, Curve::LINEAR];
                (unchanged, Step::Lut(transform, decode))
            }
        };
        let values = if layout == Layout::GrayF32 {
            Values::Curves(Arc::new(curves))
        } else {
            Values::Tables(tables(&curves, layout, full_range))
        };
        Ok(Self {
            layout,
            alpha,
            to_working: IDENTITY,
            is_hdr,
            work: Work::Linear { values, step },
        })
    }

    pub fn output(&self) -> Output {
        match self.work {
            Work::Bytes { .. } => Output::Srgb8,
            Work::Linear { .. } => Output::LinearF16,
        }
    }

    /// The result can be brighter than white, see [`roll_off`].
    pub fn is_hdr(&self) -> bool {
        self.is_hdr
    }

    /// Linear light in the primaries of the result to linear Rec.2020.
    pub fn to_working(&self) -> Mat3 {
        self.to_working
    }

    /// Converts one row or a part of it. Never fails and never allocates.
    ///
    /// Both slices hold the same number of whole pixels, else the function panics.
    pub fn convert(&self, from: &[u8], to: &mut [u8]) {
        let (size, out_size) = (self.layout.bytes(), self.output().bytes());
        assert!(
            from.len().is_multiple_of(size)
                && to.len().is_multiple_of(out_size)
                && from.len() / size == to.len() / out_size,
            "{} bytes of {:?} do not fit {} bytes",
            from.len(),
            self.layout,
            to.len()
        );
        match &self.work {
            Work::Bytes {
                curves,
                linear,
                srgb,
            } => {
                let curves = curves.as_deref();
                self.convert_bytes(from, to, curves, linear, *srgb);
            }
            Work::Linear { values, step } => {
                let blocks = from.chunks(BLOCK * size).zip(to.chunks_mut(BLOCK * 8));
                for (from, to) in blocks {
                    let mut pixels = [[0.0, 0.0, 0.0, 1.0]; BLOCK];
                    let pixels = &mut pixels[..from.len() / size];
                    values.read(self.layout, from, pixels);
                    if !self.alpha {
                        pixels.iter_mut().for_each(|pixel| pixel[3] = 1.0);
                    }
                    step.apply(pixels);
                    for (to, [r, g, b, a]) in to.as_chunks_mut::<8>().0.iter_mut().zip(pixels) {
                        let premultiplied = [*r * *a, *g * *a, *b * *a, *a];
                        let halves = premultiplied.map(|v| half::from_f32(v).to_ne_bytes());
                        to.copy_from_slice(halves.as_flattened());
                    }
                }
            }
        }
    }

    fn convert_bytes(
        &self,
        from: &[u8],
        to: &mut [u8],
        curves: Option<&[[u8; 256]; 3]>,
        linear: &[[f32; 256]; 3],
        srgb: SrgbBytes,
    ) {
        let curve = |[r, g, b]: [u8; 3]| match curves {
            None => [r, g, b],
            Some([red, green, blue]) => [
                red[usize::from(r)],
                green[usize::from(g)],
                blue[usize::from(b)],
            ],
        };
        let to = to.as_chunks_mut::<4>().0;
        if self.layout == Layout::Gray8 {
            for (to, gray) in to.iter_mut().zip(from) {
                let [r, g, b] = curve([*gray; 3]);
                *to = [r, g, b, 255];
            }
            return;
        }
        for (to, &[r, g, b, a]) in to.iter_mut().zip(from.as_chunks::<4>().0) {
            let [r, g, b] = match a {
                0 if self.alpha => [0; 3],
                1..=254 if self.alpha => {
                    let part = f32::from(a) / 255.0;
                    let light = |channel: usize, value: u8| {
                        srgb.encode(linear[channel][usize::from(value)] * part)
                    };
                    [light(0, r), light(1, g), light(2, b)]
                }
                _ => curve([r, g, b]),
            };
            *to = [r, g, b, if self.alpha { a } else { 255 }];
        }
    }
}

impl Work {
    fn bytes(curves: &[Curve; 3], full_range: bool) -> Self {
        let srgb = SrgbBytes::get();
        let tables = tables(curves, Layout::Gray8, full_range);
        let linear = tables.map(|table| std::array::from_fn(|value| table[value]));
        let bytes = linear.map(|table: [f32; 256]| table.map(|light| srgb.encode(light)));
        // The curve that profiles call sRGB is a table with rounded points.
        let same = |table: &[u8; 256]| (0..=255u8).zip(table).all(|(i, v)| i.abs_diff(*v) <= 1);
        Self::Bytes {
            curves: (!bytes.iter().all(same)).then(|| Arc::new(bytes)),
            linear: Arc::new(linear),
            srgb,
        }
    }
}

/// What each value of a sample becomes. Equal curves share their table.
fn tables(curves: &[Curve; 3], layout: Layout, full_range: bool) -> [Arc<[f32]>; 3] {
    let [red, green, blue] = curves;
    let first = table(red, layout, full_range);
    let second = if green == red {
        first.clone()
    } else {
        table(green, layout, full_range)
    };
    let third = if blue == red {
        first.clone()
    } else if blue == green {
        second.clone()
    } else {
        table(blue, layout, full_range)
    };
    [first, second, third]
}

fn table(curve: &Curve, layout: Layout, full_range: bool) -> Arc<[f32]> {
    let bits = match layout {
        Layout::Rgba8 | Layout::Gray8 => 8,
        Layout::Rgb10A2 => 10,
        Layout::Rgba16 | Layout::Gray16 => 16,
        // The index is the bit pattern.
        Layout::Rgba16F | Layout::GrayF32 => {
            let bits = 0..=u16::MAX;
            return bits.map(|bits| curve.eval(half::to_f32(bits))).collect();
        }
    };
    let (black, steps) = if full_range {
        (0.0, ((1u32 << bits) - 1) as f32)
    } else {
        let unit = (1u32 << (bits - 8)) as f32;
        (16.0 * unit, 219.0 * unit)
    };
    let codes = 0..1u32 << bits;
    codes
        .map(|code| curve.eval((code as f32 - black) / steps))
        .collect()
}

impl Values {
    /// Fills in one pixel per element. Alpha is 1 where the layout has none.
    fn read(&self, layout: Layout, from: &[u8], to: &mut [[f32; 4]]) {
        let look_up = |[r, g, b]: [usize; 3], alpha: f32| match self {
            Self::Tables([red, green, blue]) => [red[r], green[g], blue[b], alpha],
            // Only GrayF32 has no tables.
            Self::Curves(_) => [0.0, 0.0, 0.0, alpha],
        };
        match layout {
            Layout::Rgba8 => {
                for (to, &[r, g, b, a]) in to.iter_mut().zip(from.as_chunks().0) {
                    *to = look_up([r, g, b].map(usize::from), f32::from(a) / 255.0);
                }
            }
            Layout::Rgb10A2 => {
                for (to, bytes) in to.iter_mut().zip(from.as_chunks().0) {
                    let word = u32::from_ne_bytes(*bytes);
                    let channel = |shift: u32| (word >> shift & 0x3ff) as usize;
                    let alpha = (word >> 30) as f32 / 3.0;
                    *to = look_up([channel(0), channel(10), channel(20)], alpha);
                }
            }
            Layout::Rgba16 | Layout::Rgba16F => {
                for (to, bytes) in to.iter_mut().zip(from.as_chunks::<8>().0) {
                    let &[r0, r1, g0, g1, b0, b1, a0, a1] = bytes;
                    let rgb = [[r0, r1], [g0, g1], [b0, b1]].map(u16::from_ne_bytes);
                    let alpha = u16::from_ne_bytes([a0, a1]);
                    let alpha = if layout == Layout::Rgba16 {
                        f32::from(alpha) / 65535.0
                    } else {
                        half::to_f32(alpha).clamp(0.0, 1.0)
                    };
                    *to = look_up(rgb.map(usize::from), alpha);
                }
            }
            Layout::Gray8 => {
                for (to, gray) in to.iter_mut().zip(from) {
                    *to = look_up([usize::from(*gray); 3], 1.0);
                }
            }
            Layout::Gray16 => {
                for (to, bytes) in to.iter_mut().zip(from.as_chunks().0) {
                    *to = look_up([usize::from(u16::from_ne_bytes(*bytes)); 3], 1.0);
                }
            }
            Layout::GrayF32 => {
                let Self::Curves(curves) = self else { return };
                let [red, green, blue] = &**curves;
                for (to, bytes) in to.iter_mut().zip(from.as_chunks().0) {
                    let gray = f32::from_ne_bytes(*bytes);
                    let r = red.eval(gray);
                    let of = |curve: &Curve| if curve == red { r } else { curve.eval(gray) };
                    *to = [r, of(green), of(blue), 1.0];
                }
            }
        }
    }
}

impl Step {
    /// Leaves alpha alone.
    fn apply(&self, pixels: &mut [[f32; 4]]) {
        match self {
            Self::Matrix(matrix) if *matrix == IDENTITY => {}
            Self::Matrix(matrix) => {
                for pixel in pixels {
                    *pixel = multiply(matrix, *pixel);
                }
            }
            Self::Hlg(matrix) => {
                for pixel in pixels {
                    let [r, g, b, a] = multiply(matrix, *pixel);
                    let light = 0.2627 * r + 0.678 * g + 0.0593 * b;
                    let gain = light.max(0.0).powf(0.2) * (1000.0 / 203.0);
                    *pixel = [r * gain, g * gain, b * gain, a];
                }
            }
            Self::Lut(transform, decode) => {
                let mut encoded = [[0.0; 4]; BLOCK];
                let encoded = &mut encoded[..pixels.len()];
                for (to, [r, g, b, _]) in encoded.iter_mut().zip(&*pixels) {
                    *to = [r.clamp(0.0, 1.0), g.clamp(0.0, 1.0), b.clamp(0.0, 1.0), 1.0];
                }
                let mut converted = [[0.0; 4]; BLOCK];
                let converted = &mut converted[..pixels.len()];
                // It fails only for slices of different lengths.
                let done =
                    transform.transform(encoded.as_flattened(), converted.as_flattened_mut());
                debug_assert!(done.is_ok(), "{done:?}");
                let light = |v: f32| decode[usize::from((v * 65535.0 + 0.5) as u16)];
                for (to, &[r, g, b, _]) in pixels.iter_mut().zip(&*converted) {
                    *to = [light(r), light(g), light(b), to[3]];
                }
            }
        }
    }
}

/// Fits light above white into the last fifth of a display without HDR, so that bright parts keep
/// their steps. `display.wgsl` has the same.
pub fn roll_off(light: [f32; 3]) -> [f32; 3] {
    const START: f32 = 0.8;
    let peak = light.into_iter().fold(0.0, f32::max);
    if peak <= START {
        return light;
    }
    let room = 1.0 - START;
    let new_peak = 1.0 - room * room / (peak + room - START);
    // The brightest colours lose some of their strength, as they do to the eye.
    let gray = 1.0 - 1.0 / (0.15 * (peak - new_peak) + 1.0);
    light.map(|v| {
        let pressed = v * new_peak / peak;
        pressed + (new_peak - pressed) * gray
    })
}

fn multiply(m: &Mat3, [r, g, b, a]: [f32; 4]) -> [f32; 4] {
    let row = |i: usize| m[0][i] * r + m[1][i] * g + m[2][i] * b;
    [row(0), row(1), row(2), a]
}

impl fmt::Debug for Work {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Bytes { curves: None, .. } => "Bytes",
            Self::Bytes { .. } => "BytesWithCurves",
            Self::Linear { step, .. } => match step {
                Step::Matrix(_) => "Matrix",
                Step::Hlg(_) => "Hlg",
                Step::Lut(..) => "Lut",
            },
        })
    }
}

#[cfg(test)]
mod tests;
