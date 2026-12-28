//! Pixels in linear light with premultiplied alpha, for every step that averages them.

use std::sync::OnceLock;

use fast_image_resize::pixels::F32x4;
use fm_core::{AllocError, Alpha, ColorInfo, PixelFormat};

/// Red, green, blue and alpha. Gray pictures use the first three alike.
pub type Pixel = F32x4;

/// Memory for `len` elements, where a failed allocation is an error.
pub fn zeroed<T: Clone + Default>(len: usize) -> Result<Vec<T>, AllocError> {
    let mut memory = Vec::new();
    let bytes = len.saturating_mul(size_of::<T>()) as u64;
    memory
        .try_reserve_exact(len)
        .map_err(|_| AllocError { bytes })?;
    memory.resize(len, T::default());
    Ok(memory)
}

/// Converts rows of one pixel format to [`Pixel`] and back.
pub struct Linear {
    format: PixelFormat,
    has_alpha: bool,
    /// The file already stores linear light.
    is_linear: bool,
    /// Linear value of every 8 or 16 bit sample.
    table: &'static [f32],
}

impl Linear {
    /// Every curve except a linear one counts as sRGB, which is close enough for averages.
    /// Returns `None` for formats that cannot be converted pixel by pixel.
    pub fn new(format: PixelFormat, alpha: Alpha, color: &ColorInfo) -> Option<Self> {
        let is_linear = matches!(color, ColorInfo::Cicp { transfer: 8, .. });
        let table = match format {
            PixelFormat::Rgba8 | PixelFormat::Gray8 => values(false, is_linear),
            PixelFormat::Rgba16 | PixelFormat::Gray16 => values(true, is_linear),
            PixelFormat::Rgba16F | PixelFormat::GrayF32 => &[],
            _ => return None,
        };
        Some(Self {
            format,
            has_alpha: alpha == Alpha::Straight,
            is_linear,
            table,
        })
    }

    pub fn decode(&self, from: &[u8], to: &mut [Pixel]) {
        let look_up = |sample: usize| self.table[sample];
        match self.format {
            PixelFormat::Gray8 => {
                for (to, from) in to.iter_mut().zip(from) {
                    *to = gray(look_up(usize::from(*from)));
                }
            }
            PixelFormat::Gray16 => {
                for (to, from) in to.iter_mut().zip(from.as_chunks().0) {
                    *to = gray(look_up(usize::from(u16::from_ne_bytes(*from))));
                }
            }
            PixelFormat::GrayF32 => {
                for (to, from) in to.iter_mut().zip(from.as_chunks().0) {
                    *to = gray(f32::from_ne_bytes(*from));
                }
            }
            PixelFormat::Rgba8 => {
                for (to, [r, g, b, a]) in to.iter_mut().zip(from.as_chunks().0) {
                    let color = [r, g, b].map(|v| look_up(usize::from(*v)));
                    *to = self.pixel(color, f32::from(*a) / 255.0);
                }
            }
            _ => {
                for (to, from) in to.iter_mut().zip(from.as_chunks::<8>().0) {
                    let [r, g, b, a] = samples(from);
                    *to = if self.format == PixelFormat::Rgba16 {
                        let color = [r, g, b].map(|v| look_up(usize::from(v)));
                        self.pixel(color, f32::from(a) / 65535.0)
                    } else {
                        self.pixel([r, g, b].map(from_half), from_half(a))
                    };
                }
            }
        }
    }

    pub fn encode(&self, from: &[Pixel], to: &mut [u8]) {
        match self.format {
            PixelFormat::Gray8 => {
                for (to, from) in to.iter_mut().zip(from) {
                    *to = self.narrow(from.0[0]);
                }
            }
            PixelFormat::Gray16 => {
                for (to, from) in to.as_chunks_mut().0.iter_mut().zip(from) {
                    *to = self.wide(from.0[0]).to_ne_bytes();
                }
            }
            PixelFormat::GrayF32 => {
                for (to, from) in to.as_chunks_mut().0.iter_mut().zip(from) {
                    *to = from.0[0].to_ne_bytes();
                }
            }
            PixelFormat::Rgba8 => {
                for (to, from) in to.as_chunks_mut().0.iter_mut().zip(from) {
                    let ([r, g, b], a) = self.straight(from);
                    let color = [r, g, b].map(|v| self.narrow(v));
                    *to = [color[0], color[1], color[2], unit(a, 255.0) as u8];
                }
            }
            _ => {
                for (to, from) in to.as_chunks_mut::<8>().0.iter_mut().zip(from) {
                    let ([r, g, b], a) = self.straight(from);
                    let pixel = if self.format == PixelFormat::Rgba16 {
                        let color = [r, g, b].map(|v| self.wide(v));
                        [color[0], color[1], color[2], unit(a, 65535.0) as u16]
                    } else {
                        [r, g, b, a].map(to_half)
                    };
                    for (to, sample) in to.as_chunks_mut().0.iter_mut().zip(pixel) {
                        *to = sample.to_ne_bytes();
                    }
                }
            }
        }
    }

    fn pixel(&self, [r, g, b]: [f32; 3], alpha: f32) -> Pixel {
        if self.has_alpha {
            Pixel::new([r * alpha, g * alpha, b * alpha, alpha])
        } else {
            Pixel::new([r, g, b, 1.0])
        }
    }

    fn straight(&self, pixel: &Pixel) -> ([f32; 3], f32) {
        let [r, g, b, a] = pixel.0;
        if !self.has_alpha {
            ([r, g, b], 1.0)
        } else if a <= 0.0 {
            ([0.0; 3], 0.0)
        } else {
            ([r / a, g / a, b / a], a.min(1.0))
        }
    }

    fn narrow(&self, value: f32) -> u8 {
        if self.is_linear {
            unit(value, 255.0) as u8
        } else {
            srgb_bytes()[unit(value, 65535.0) as usize]
        }
    }

    fn wide(&self, value: f32) -> u16 {
        let value = value.clamp(0.0, 1.0);
        unit(
            if self.is_linear {
                value
            } else {
                from_linear(value)
            },
            65535.0,
        ) as u16
    }
}

/// The linear value of every sample with 8 or 16 bits.
fn values(is_wide: bool, is_linear: bool) -> &'static [f32] {
    static VALUES: [OnceLock<Vec<f32>>; 4] = [const { OnceLock::new() }; 4];
    let place = usize::from(is_wide) * 2 + usize::from(is_linear);
    VALUES[place].get_or_init(|| {
        let last = if is_wide { 65535 } else { 255 };
        let value = |step: u32| {
            let value = step as f32 / last as f32;
            if is_linear { value } else { to_linear(value) }
        };
        (0..=last).map(value).collect()
    })
}

fn gray(value: f32) -> Pixel {
    Pixel::new([value, value, value, 1.0])
}

fn samples(bytes: &[u8; 8]) -> [u16; 4] {
    let [r0, r1, g0, g1, b0, b1, a0, a1] = *bytes;
    [[r0, r1], [g0, g1], [b0, b1], [a0, a1]].map(u16::from_ne_bytes)
}

/// `value` from 0 to 1 as the nearest step from 0 to `max`.
fn unit(value: f32, max: f32) -> u32 {
    (value.clamp(0.0, 1.0) * max + 0.5) as u32
}

fn to_linear(value: f32) -> f32 {
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

fn from_linear(value: f32) -> f32 {
    if value <= 0.003_130_8 {
        value * 12.92
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    }
}

/// The sRGB byte that is nearest to each of 65536 linear steps.
fn srgb_bytes() -> &'static [u8] {
    static BYTES: OnceLock<Vec<u8>> = OnceLock::new();
    BYTES.get_or_init(|| {
        let upper_end = |byte: u8| to_linear((f32::from(byte) + 0.5) / 255.0);
        let mut byte = 0;
        (0..65536)
            .map(|step| {
                while byte < 255 && step as f32 / 65535.0 >= upper_end(byte) {
                    byte += 1;
                }
                byte
            })
            .collect()
    })
}

/// To a half float, rounded to the nearest. Values out of range become the largest one.
pub fn to_half(value: f32) -> u16 {
    if value.is_nan() {
        return 0;
    }
    let bits = value.to_bits();
    let sign = (bits >> 16) & 0x8000;
    let magnitude = bits & 0x7fff_ffff;
    let half = if magnitude >= 0x477f_f000 {
        0x7bff
    } else if magnitude < 0x3880_0000 {
        // Below 2^-14 the steps have the constant size 2^-24.
        (f32::from_bits(magnitude) * 16_777_216.0).round_ties_even() as u32
    } else {
        let rounded = magnitude + 0x0fff + ((magnitude >> 13) & 1);
        (rounded - 0x3800_0000) >> 13
    };
    (sign | half) as u16
}

pub fn from_half(half: u16) -> f32 {
    let bits = u32::from(half);
    let sign = (bits & 0x8000) << 16;
    let magnitude = bits & 0x7fff;
    let value = match magnitude {
        0..0x0400 => magnitude as f32 / 16_777_216.0,
        0x0400..0x7c00 => f32::from_bits((magnitude << 13) + 0x3800_0000),
        _ => f32::from_bits((magnitude << 13) | 0x7f80_0000),
    };
    f32::from_bits(value.to_bits() | sign)
}

/// Averages blocks of `factor` pixels. The blocks at the right and lower edge may be smaller.
pub struct BoxFilter {
    factor: [u32; 2],
    height: u32,
    sums: Vec<Pixel>,
    /// Rows of the current block that have arrived.
    rows: u32,
}

impl BoxFilter {
    pub fn new(width: u32, height: u32, factor: [u32; 2]) -> Result<Self, AllocError> {
        Ok(Self {
            factor,
            height,
            sums: zeroed(width.div_ceil(factor[0]) as usize)?,
            rows: 0,
        })
    }

    /// Takes row `y`. Rows come from top to bottom or from bottom to top. The last row of a block
    /// returns the finished row, which is number `y / factor[1]`.
    pub fn add(&mut self, y: u32, row: &[Pixel]) -> Option<&[Pixel]> {
        let [across, down] = self.factor;
        if self.rows == 0 {
            self.sums.fill(Pixel::default());
        }
        for (sum, block) in self.sums.iter_mut().zip(row.chunks(across as usize)) {
            for pixel in block {
                for (sum, value) in sum.0.iter_mut().zip(pixel.0) {
                    *sum += value;
                }
            }
        }
        self.rows += 1;
        if self.rows < down.min(self.height - y / down * down) {
            return None;
        }
        for (sum, block) in self.sums.iter_mut().zip(row.chunks(across as usize)) {
            let scale = 1.0 / (self.rows as f32 * block.len() as f32);
            for sum in &mut sum.0 {
                *sum *= scale;
            }
        }
        self.rows = 0;
        Some(&self.sums)
    }
}

/// Steps of linear light in [`ByteFilter`].
const STEPS: u64 = 8191;
/// Pixels whose sum fits into the 21 bits that a channel has there.
const RUN: usize = 256;

/// Red, green and blue in one number, each with 21 bits. One addition is enough for all three.
type Packed = [[u64; 256]; 3];

fn packed(is_linear: bool) -> &'static Packed {
    static TABLES: [OnceLock<Packed>; 2] = [const { OnceLock::new() }; 2];
    TABLES[usize::from(is_linear)].get_or_init(|| {
        let steps = values(false, is_linear);
        [0, 21, 42].map(|place| {
            std::array::from_fn(|byte| ((steps[byte] * STEPS as f32 + 0.5) as u64) << place)
        })
    })
}

fn unpacked(sum: u64) -> [u64; 3] {
    [0, 21, 42].map(|place| sum >> place & 0x1f_ffff)
}

/// Does the work of [`Linear::decode`] and [`BoxFilter`] in one step, for pictures with 8 bits.
pub struct ByteFilter {
    tables: &'static Packed,
    is_gray: bool,
    has_alpha: bool,
    factor: [u32; 2],
    width: u32,
    height: u32,
    /// Sums of the colours, times alpha, and of alpha from 0 to 255.
    sums: Vec<[u64; 4]>,
    out: Vec<Pixel>,
    /// Rows of the current block that have arrived.
    rows: u32,
}

impl ByteFilter {
    /// `None` for formats with more bits.
    pub fn new(
        linear: &Linear,
        size: [u32; 2],
        factor: [u32; 2],
    ) -> Result<Option<Self>, AllocError> {
        if !matches!(linear.format, PixelFormat::Rgba8 | PixelFormat::Gray8) {
            return Ok(None);
        }
        let [width, height] = size;
        let across = width.div_ceil(factor[0]) as usize;
        Ok(Some(Self {
            tables: packed(linear.is_linear),
            is_gray: linear.format == PixelFormat::Gray8,
            has_alpha: linear.has_alpha,
            factor,
            width,
            height,
            sums: zeroed(across)?,
            out: zeroed(across)?,
            rows: 0,
        }))
    }

    /// Like [`BoxFilter::add`].
    pub fn add(&mut self, y: u32, row: &[u8]) -> Option<&[Pixel]> {
        let [across, down] = self.factor.map(|factor| factor as usize);
        if self.rows == 0 {
            self.sums.fill([0; 4]);
        }
        if self.is_gray {
            self.add_gray(row, across);
        } else {
            let (row, _) = row.as_chunks::<4>();
            if self.has_alpha {
                self.add_clear(row, across);
            } else {
                self.add_opaque(row, across);
            }
        }
        self.rows += 1;
        let down = down as u32;
        if self.rows < down.min(self.height - y / down * down) {
            return None;
        }
        let mut rest = self.width;
        for (out, sum) in self.out.iter_mut().zip(&self.sums) {
            let count = self.rows as f32 * rest.min(self.factor[0]) as f32;
            rest = rest.saturating_sub(self.factor[0]);
            let scale = 1.0 / (count * STEPS as f32);
            let [r, g, b, a] = sum.map(|sum| sum as f32);
            let alpha = if self.has_alpha {
                a / (count * 255.0)
            } else {
                1.0
            };
            *out = Pixel::new([r * scale, g * scale, b * scale, alpha]);
        }
        self.rows = 0;
        Some(&self.out)
    }

    fn add_opaque(&mut self, row: &[[u8; 4]], across: usize) {
        let [red, green, blue] = self.tables;
        for (sum, block) in self.sums.iter_mut().zip(row.chunks(across)) {
            for run in block.chunks(RUN) {
                let mut all = 0;
                for [r, g, b, _] in run {
                    all += red[usize::from(*r)] + green[usize::from(*g)] + blue[usize::from(*b)];
                }
                for (sum, part) in sum.iter_mut().zip(unpacked(all)) {
                    *sum += part;
                }
            }
        }
    }

    fn add_clear(&mut self, row: &[[u8; 4]], across: usize) {
        let [red, green, blue] = self.tables;
        for (sum, block) in self.sums.iter_mut().zip(row.chunks(across)) {
            for run in block.chunks(RUN) {
                let mut all = 0;
                for [r, g, b, a] in run {
                    let color =
                        red[usize::from(*r)] + green[usize::from(*g)] + blue[usize::from(*b)];
                    match a {
                        0 => continue,
                        255 => all += color,
                        a => {
                            for (sum, part) in sum.iter_mut().zip(unpacked(color)) {
                                *sum += (part * u64::from(*a) + 127) / 255;
                            }
                        }
                    }
                    sum[3] += u64::from(*a);
                }
                for (sum, part) in sum.iter_mut().zip(unpacked(all)) {
                    *sum += part;
                }
            }
        }
    }

    fn add_gray(&mut self, row: &[u8], across: usize) {
        let [table, ..] = self.tables;
        for (sum, block) in self.sums.iter_mut().zip(row.chunks(across)) {
            let part: u64 = block.iter().map(|byte| table[usize::from(*byte)]).sum();
            for sum in &mut sum[..3] {
                *sum += part;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip(format: PixelFormat, alpha: Alpha, color: &ColorInfo, bytes: &[u8]) -> Vec<u8> {
        let linear = Linear::new(format, alpha, color).unwrap();
        let mut row = vec![Pixel::default(); bytes.len() / format.block_bytes() as usize];
        linear.decode(bytes, &mut row);
        let mut back = vec![0; bytes.len()];
        linear.encode(&row, &mut back);
        back
    }

    #[test]
    fn samples_survive_the_way_through_linear_light() {
        let linear_curve = ColorInfo::Cicp {
            primaries: 1,
            transfer: 8,
            matrix: 0,
            full_range: true,
        };
        let narrow: Vec<u8> = (0..=255).collect();
        let wide: Vec<u8> = (0..=u16::MAX).flat_map(u16::to_ne_bytes).collect();
        for color in [&ColorInfo::Srgb, &linear_curve] {
            for format in [PixelFormat::Gray8, PixelFormat::Rgba8] {
                assert_eq!(
                    round_trip(
                        format,
                        Alpha::Opaque,
                        color,
                        &opaque(format, narrow.clone())
                    ),
                    opaque(format, narrow.clone())
                );
            }
            let back = round_trip(PixelFormat::Gray16, Alpha::Opaque, color, &wide);
            for (a, b) in back.as_chunks().0.iter().zip(wide.as_chunks().0) {
                assert!(u16::from_ne_bytes(*a).abs_diff(u16::from_ne_bytes(*b)) <= 1);
            }
        }
    }

    fn opaque(format: PixelFormat, mut bytes: Vec<u8>) -> Vec<u8> {
        if format == PixelFormat::Rgba8 {
            bytes.iter_mut().skip(3).step_by(4).for_each(|a| *a = 255);
        }
        bytes
    }

    #[test]
    fn hidden_colours_do_not_mix_in() {
        let linear = Linear::new(PixelFormat::Rgba8, Alpha::Straight, &ColorInfo::Srgb).unwrap();
        let mut row = [Pixel::default(); 2];
        linear.decode(&[200, 100, 50, 255, 0, 255, 0, 0], &mut row);
        let mut filter = BoxFilter::new(2, 1, [2, 1]).unwrap();
        let mut out = [0; 4];
        linear.encode(filter.add(0, &row).unwrap(), &mut out);
        assert_eq!(out, [200, 100, 50, 128]);
    }

    #[test]
    fn halves_are_the_nearest_ones() {
        for (value, half) in [
            (0.0, 0),
            (1.0, 0x3c00),
            (-2.0, 0xc000),
            (65504.0, 0x7bff),
            (1e9, 0x7bff),
            (f32::NAN, 0),
            (6.0e-8, 1),
            (1.0 + 1.0 / 2048.0, 0x3c00),
            (1.0 + 3.0 / 2048.0, 0x3c02),
        ] {
            assert_eq!(to_half(value), half, "{value}");
        }
        for half in 0..0x7c00 {
            assert_eq!(to_half(from_half(half)), half);
        }
    }

    #[test]
    fn bytes_are_averaged_like_floats() {
        let row: Vec<u8> = (0..700_u32 * 4).map(|i| ((i * 7919) >> 5) as u8).collect();
        for (format, alpha, across) in [
            (PixelFormat::Rgba8, Alpha::Opaque, 5),
            (PixelFormat::Rgba8, Alpha::Straight, 3),
            (PixelFormat::Rgba8, Alpha::Straight, 600),
            (PixelFormat::Gray8, Alpha::Opaque, 7),
        ] {
            let linear = Linear::new(format, alpha, &ColorInfo::Srgb).unwrap();
            let width = row.len() as u32 / format.block_bytes();
            let mut pixels = vec![Pixel::default(); width as usize];
            linear.decode(&row, &mut pixels);
            let mut slow = BoxFilter::new(width, 3, [across, 2]).unwrap();
            let mut fast = ByteFilter::new(&linear, [width, 3], [across, 2])
                .unwrap()
                .unwrap();
            for y in 0..3 {
                let (slow, fast) = (slow.add(y, &pixels), fast.add(y, &row));
                assert_eq!(slow.is_some(), fast.is_some());
                for (a, b) in slow.into_iter().flatten().zip(fast.into_iter().flatten()) {
                    for (a, b) in a.0.iter().zip(b.0) {
                        assert!((a - b).abs() < 1.0 / 8191.0, "{format:?}: {a} and {b}");
                    }
                }
            }
        }
    }

    #[test]
    fn blocks_at_the_edge_are_smaller() {
        let mut filter = BoxFilter::new(3, 3, [2, 2]).unwrap();
        let row = |v: [f32; 3]| v.map(gray);
        // From bottom to top, as BMP files are stored.
        let last = filter.add(2, &row([1.0, 3.0, 8.0])).unwrap();
        assert_eq!([last[0].0[0], last[1].0[0]], [2.0, 8.0]);
        assert!(filter.add(1, &row([1.0, 1.0, 1.0])).is_none());
        let first = filter.add(0, &row([3.0, 3.0, 5.0])).unwrap();
        assert_eq!([first[0].0[0], first[1].0[0]], [2.0, 3.0]);
    }
}
