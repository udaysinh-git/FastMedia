//! Thumbnails as blocks of 4 x 4 pixels, which a GPU samples without a decode: BC7 for the picture
//! and BC1 for the tiny one, 14 section 2.
//!
//! The encoder is made for speed. It writes only mode 6 of BC7, one line through all colours of
//! the block, and mode 1 where that line fits badly, two lines with a border between them.

// The loops over one index of several arrays become vector code.
#![allow(clippy::needless_range_loop)]

use std::sync::{Arc, LazyLock};

use fm_core::{Alpha, Cancel, DecodeCtx, DecodeError, PixelBuf, PixelFormat, Size, UploadFormat};

use crate::simd::fast;
use crate::thumb::Rows;
use crate::{Prepared, resize};

/// Side of a tiny picture. It is squeezed into the square, whatever its shape is.
pub const TINY_SIDE: u32 = 32;

/// Mode 1 is tried when mode 6 is further off than this, as the sum of the squares over the 48
/// values of a block. It stands for 45 dB.
const GOOD_ENOUGH: i32 = 96;

const WEIGHTS_16: [i16; 16] = [0, 4, 9, 13, 17, 21, 26, 30, 34, 38, 43, 47, 51, 55, 60, 64];
const WEIGHTS_8: [i16; 16] = [0, 9, 18, 27, 37, 46, 55, 64, 0, 0, 0, 0, 0, 0, 0, 0];

/// The two subsets of mode 1. Bit `i` says that pixel `i` belongs to the second one.
const PARTITIONS: [u16; 64] = [
    0xcccc, 0x8888, 0xeeee, 0xecc8, 0xc880, 0xfeec, 0xfec8, 0xec80, //
    0xc800, 0xffec, 0xfe80, 0xe800, 0xffe8, 0xff00, 0xfff0, 0xf000, //
    0xf710, 0x008e, 0x7100, 0x08ce, 0x008c, 0x7310, 0x3100, 0x8cce, //
    0x088c, 0x3110, 0x6666, 0x366c, 0x17e8, 0x0ff0, 0x718e, 0x399c, //
    0xaaaa, 0xf0f0, 0x5a5a, 0x33cc, 0x3c3c, 0x55aa, 0x9696, 0xa55a, //
    0x73ce, 0x13c8, 0x324c, 0x3bdc, 0x6996, 0xc33c, 0x9966, 0x0660, //
    0x0272, 0x04e4, 0x4e40, 0x2720, 0xc936, 0x936c, 0x39c6, 0x639c, //
    0x9336, 0x9cc6, 0x817e, 0xe718, 0xccf0, 0x0fcc, 0x7744, 0xee22, //
];

/// The pixel of the second subset whose index is stored without its highest bit.
const ANCHORS: [u8; 64] = [
    15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, //
    15, 2, 8, 2, 2, 8, 8, 15, 2, 8, 2, 2, 8, 8, 2, 2, //
    15, 15, 6, 8, 2, 8, 15, 15, 2, 8, 2, 2, 2, 15, 15, 6, //
    6, 2, 6, 8, 15, 15, 2, 2, 15, 15, 15, 15, 15, 2, 2, 15, //
];

/// A tiny picture.
#[derive(Clone, Debug)]
pub struct Tiny {
    /// BC1 in sRGB with [`TINY_SIDE`] pixels on each side, 512 bytes.
    pub blocks: Vec<u8>,
    /// Of the whole picture, in sRGB with straight alpha.
    pub average: [u8; 4],
}

/// A thumbnail as BC7, premultiplied and in sRGB, as the pages of the GPU hold it. `pixels` have
/// the format `Rgba8`.
pub fn thumb_blocks(pixels: &PixelBuf, cancel: &Cancel) -> Result<Vec<u8>, DecodeError> {
    let prepared = Prepared::new(pixels)?;
    if prepared.format != UploadFormat::Rgba8Srgb {
        return Err(DecodeError::damaged("not a thumbnail"));
    }
    let mut rows = Rows::default();
    prepared.write(pixels, &mut rows, cancel)?;
    let has_alpha = pixels.alpha == Alpha::Straight;
    let size = pixels.size();
    Ok(fast(
        #[inline(always)]
        || encode_bc7(&rows.0, size, has_alpha),
    ))
}

pub fn tiny_blocks(pixels: &Arc<PixelBuf>, ctx: &DecodeCtx) -> Result<Tiny, DecodeError> {
    let small = resize(pixels, Size::new(TINY_SIDE, TINY_SIDE), ctx)?;
    let (texels, _) = small.bytes().as_chunks::<4>();
    let has_alpha = small.alpha == Alpha::Straight;
    let (mut sum, mut alpha) = ([0_u32; 3], 0_u32);
    for texel in texels {
        let part = if has_alpha { u32::from(texel[3]) } else { 255 };
        alpha += part;
        for (sum, value) in sum.iter_mut().zip(texel) {
            *sum += u32::from(*value) * part;
        }
    }
    let [r, g, b] = sum.map(|sum| (sum / alpha.max(1)) as u8);
    let average = [r, g, b, (alpha / texels.len().max(1) as u32) as u8];
    let side = TINY_SIDE as usize;
    let mut blocks = Vec::with_capacity(side * side / 2);
    fast(
        #[inline(always)]
        || {
            for top in (0..side).step_by(4) {
                for left in (0..side).step_by(4) {
                    let block: [[u8; 4]; 16] = std::array::from_fn(|i| {
                        let [r, g, b, a] = texels[(top + i / 4) * side + left + i % 4];
                        [r, g, b, if has_alpha { a } else { 255 }]
                    });
                    blocks.extend_from_slice(&encode_bc1(&block));
                }
            }
        },
    );
    Ok(Tiny { blocks, average })
}

/// The pixels of [`thumb_blocks`] with straight alpha, for a picture that is made from
/// thumbnails.
pub fn thumb_pixels(blocks: &[u8], size: Size, has_alpha: bool) -> Result<PixelBuf, DecodeError> {
    if size.is_empty() || blocks.len() as u64 != PixelFormat::Bc7.bytes(size) {
        return Err(DecodeError::damaged("a thumbnail of another size"));
    }
    let alpha = if has_alpha {
        Alpha::Straight
    } else {
        Alpha::Opaque
    };
    let mut out = PixelBuf::new(PixelFormat::Rgba8, size, alpha)?;
    out.color_assumed = false;
    let (width, height) = (size.width as usize, size.height as usize);
    let (blocks, _) = blocks.as_chunks::<16>();
    let mut texels = [0; 64];
    for (index, block) in blocks.iter().enumerate() {
        let across = width.div_ceil(4);
        let (left, top) = (index % across * 4, index / across * 4);
        bcdec_rs::bc7(block, &mut texels, 16);
        let part = (width - left).min(4) * 4;
        for (y, row) in (top..height).zip(texels.as_chunks::<16>().0) {
            let at = (y * width + left) * 4;
            out.bytes_mut()[at..at + part].copy_from_slice(&row[..part]);
        }
    }
    if has_alpha {
        let (texels, _) = out.bytes_mut().as_chunks_mut::<4>();
        texels.iter_mut().for_each(straighten);
    }
    Ok(out)
}

/// Takes the alpha channel out of a colour that was multiplied in linear light.
fn straighten(texel: &mut [u8; 4]) {
    static LINEAR: LazyLock<[f32; 256]> = LazyLock::new(|| {
        std::array::from_fn(|value| {
            let value = value as f32 / 255.0;
            if value <= 0.04045 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        })
    });
    let [r, g, b, a] = *texel;
    if a == 0 || a == 255 {
        return;
    }
    let part = f32::from(a) / 255.0;
    let color = [r, g, b].map(|value| {
        let value = (LINEAR[usize::from(value)] / part).min(1.0);
        let value = if value <= 0.003_130_8 {
            value * 12.92
        } else {
            1.055 * value.powf(1.0 / 2.4) - 0.055
        };
        (value * 255.0).round() as u8
    });
    *texel = [color[0], color[1], color[2], a];
}

/// `rows` has 4 bytes for each pixel and no padding. Blocks over the edge repeat the last pixels.
#[inline(always)]
fn encode_bc7(rows: &[u8], size: Size, has_alpha: bool) -> Vec<u8> {
    let (width, height) = (size.width as usize, size.height as usize);
    let (texels, _) = rows.as_chunks::<4>();
    let mut out = Vec::with_capacity(PixelFormat::Bc7.bytes(size) as usize);
    for top in (0..height).step_by(4) {
        let lines: [&[[u8; 4]]; 4] = std::array::from_fn(|y| {
            let y = (top + y).min(height - 1);
            &texels[y * width..][..width]
        });
        for left in (0..width).step_by(4) {
            let texel = |i: usize| lines[i / 4][(left + i % 4).min(width - 1)];
            let block: [[u8; 4]; 16] = std::array::from_fn(|i| {
                let [r, g, b, a] = texel(i);
                [r, g, b, if has_alpha { a } else { 255 }]
            });
            out.extend_from_slice(&encode_block(&block, has_alpha));
        }
    }
    out
}

/// The values of a block by channel, which is the order the processor likes.
struct Block {
    whole: [[i16; 16]; 4],
    real: [[f32; 16]; 4],
}

/// The pixels of a block that count.
struct Subset {
    /// All bits set, or none.
    whole: [i16; 16],
    /// 1 or 0.
    real: [f32; 16],
    count: i32,
}

/// A line through the colours of a subset.
struct Line {
    ends: [[f32; 4]; 2],
    /// Place of each pixel on it, from the middle of all.
    along: [f32; 16],
}

/// Both ends of a line as the block stores them.
#[derive(Clone, Copy, Default)]
struct Ends {
    /// What the decoder makes of them.
    whole: [[i16; 4]; 2],
    /// Without the shared lowest bit.
    stored: [[u8; 4]; 2],
    lowest: [u8; 2],
}

#[derive(Clone, Copy)]
struct Fit {
    ends: Ends,
    indices: [u8; 16],
    error: i32,
}

impl Block {
    #[inline(always)]
    fn new(texels: &[[u8; 4]; 16]) -> Self {
        let whole = std::array::from_fn(|c| std::array::from_fn(|i| i16::from(texels[i][c])));
        let real = std::array::from_fn(|c| std::array::from_fn(|i| f32::from(texels[i][c])));
        Self { whole, real }
    }
}

impl Subset {
    const ALL: Self = Self {
        whole: [-1; 16],
        real: [1.0; 16],
        count: 16,
    };

    #[inline(always)]
    fn new(bits: u16) -> Self {
        let is_in = |i: usize| bits >> i & 1 != 0;
        Self {
            whole: std::array::from_fn(|i| if is_in(i) { -1 } else { 0 }),
            real: std::array::from_fn(|i| if is_in(i) { 1.0 } else { 0.0 }),
            count: bits.count_ones() as i32,
        }
    }
}

/// Sums of floats keep their order, so the four lanes have to be written out.
#[inline(always)]
fn dot(a: &[f32; 16], b: &[f32; 16]) -> f32 {
    let mut lanes = [0.0_f32; 4];
    for (a, b) in a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0) {
        for (lane, (a, b)) in lanes.iter_mut().zip(a.iter().zip(b)) {
            *lane += a * b;
        }
    }
    lanes[0] + lanes[1] + lanes[2] + lanes[3]
}

/// The main direction of the colours, found by multiplying with their covariance a few times.
/// `N` is the number of channels.
#[inline(always)]
fn line<const N: usize>(block: &Block, subset: &Subset) -> Line {
    let mut values = [[0_i16; 16]; N];
    for (to, from) in values.iter_mut().zip(&block.whole) {
        for (to, (from, mask)) in to.iter_mut().zip(from.iter().zip(&subset.whole)) {
            *to = from & mask;
        }
    }
    let sums = values.map(|values| values.iter().map(|v| i32::from(*v)).sum::<i32>());
    let mut covariance = [[0.0_f32; N]; N];
    for a in 0..N {
        for b in a..N {
            let mut sum = 0;
            for i in 0..16 {
                sum += i32::from(values[a][i]) * i32::from(values[b][i]);
            }
            let value = (subset.count * sum - sums[a] * sums[b]) as f32;
            covariance[a][b] = value;
            covariance[b][a] = value;
        }
    }
    let widest = (1..N).fold(0, |best, c| {
        if covariance[c][c] > covariance[best][best] {
            c
        } else {
            best
        }
    });
    let mut axis = covariance[widest];
    for _ in 0..3 {
        let next: [f32; N] =
            std::array::from_fn(|a| (0..N).map(|b| covariance[a][b] * axis[b]).sum());
        // Keeps the numbers small. The length does not matter before the end.
        let largest = next
            .iter()
            .fold(1.0_f32, |most, value| most.max(value.abs()));
        axis = next.map(|value| value / largest);
    }
    let length = axis.iter().map(|value| value * value).sum::<f32>().sqrt();
    let axis = axis.map(|value| if length > 1e-6 { value / length } else { 0.0 });
    let middle = sums.map(|sum| sum as f32 / subset.count.max(1) as f32);

    let mut along = [0.0_f32; 16];
    for c in 0..N {
        for i in 0..16 {
            along[i] += (block.real[c][i] - middle[c]) * axis[c];
        }
    }
    // A pixel of the other subset lies in the middle, where it moves no end.
    let (mut least, mut most) = ([0.0_f32; 4], [0.0_f32; 4]);
    for k in 0..4 {
        for j in 0..4 {
            let at = along[k * 4 + j] * subset.real[k * 4 + j];
            least[j] = if at < least[j] { at } else { least[j] };
            most[j] = if at > most[j] { at } else { most[j] };
        }
    }
    let least = least.iter().fold(0.0_f32, |a, b| a.min(*b));
    let most = most.iter().fold(0.0_f32, |a, b| a.max(*b));
    let end = |at: f32| {
        std::array::from_fn(|c| {
            if c < N {
                middle[c] + axis[c] * at
            } else {
                255.0
            }
        })
    };
    Line {
        ends: [end(least), end(most)],
        along,
    }
}

/// Seven bits for each value and one more for each end. An opaque picture needs that bit for its
/// alpha channel.
#[inline(always)]
fn ends_of_mode_6(ends: &[[f32; 4]; 2], is_opaque: bool) -> Ends {
    let mut out = Ends::default();
    for (n, end) in ends.iter().enumerate() {
        let mut best = f32::MAX;
        for lowest in u8::from(is_opaque)..2 {
            let stored =
                end.map(|value| ((value - f32::from(lowest)) * 0.5 + 0.5).clamp(0.0, 127.0) as u8);
            let whole = stored.map(|value| i16::from(value) * 2 + i16::from(lowest));
            let error: f32 = (0..4)
                .map(|c| (f32::from(whole[c]) - end[c].clamp(0.0, 255.0)).powi(2))
                .sum();
            if error < best {
                best = error;
                out.whole[n] = whole;
                out.stored[n] = stored;
                out.lowest[n] = lowest;
            }
        }
    }
    out
}

/// Six bits for each value and one more that both ends share.
#[inline(always)]
fn ends_of_mode_1(ends: &[[f32; 4]; 2], _: bool) -> Ends {
    let mut out = Ends::default();
    let mut best = f32::MAX;
    for lowest in 0..2_u8 {
        let stored = ends.map(|end| {
            end.map(|value| {
                let value = value * (127.0 / 255.0) - f32::from(lowest);
                (value * 0.5 + 0.5).clamp(0.0, 63.0) as u8
            })
        });
        let whole = stored.map(|end| {
            end.map(|value| {
                let value = i16::from(value) * 2 + i16::from(lowest);
                value << 1 | value >> 6
            })
        });
        let error: f32 = (0..6)
            .map(|i| f32::from(whole[i / 3][i % 3]) - ends[i / 3][i % 3].clamp(0.0, 255.0))
            .map(|off| off * off)
            .sum();
        if error < best {
            best = error;
            out = Ends {
                whole,
                stored,
                lowest: [lowest; 2],
            };
        }
    }
    out
}

/// The nearest step for each pixel of the subset, and how far that is off.
#[inline(always)]
fn pick<const N: usize>(
    block: &Block,
    subset: &Subset,
    ends: &[[i16; 4]; 2],
    weights: &[i16; 16],
    last: u8,
) -> ([u8; 16], i32) {
    let from: [f32; N] = std::array::from_fn(|c| f32::from(ends[0][c]));
    let way: [f32; N] = std::array::from_fn(|c| f32::from(ends[1][c] - ends[0][c]));
    let length: f32 = way.iter().map(|value| value * value).sum();
    let most = f32::from(last);
    let scale = if length > 0.0 { most / length } else { 0.0 };
    let mut at = [0.0_f32; 16];
    for c in 0..N {
        for i in 0..16 {
            at[i] += (block.real[c][i] - from[c]) * (way[c] * scale);
        }
    }
    // The sum ends in the bits below the point, so the lowest bits hold the rounded number.
    const ROUND: f32 = 12_582_912.0;
    let indices = at.map(|at| ((at.clamp(0.0, most) + ROUND).to_bits() & 15) as u8);
    let weights = indices.map(|index| weights[usize::from(index)]);
    let mut error = 0;
    for c in 0..N {
        let (a, b) = (ends[0][c], ends[1][c]);
        for i in 0..16 {
            let made = ((64 - weights[i]) * a + weights[i] * b + 32) >> 6;
            let off = i32::from((made - block.whole[c][i]) & subset.whole[i]);
            error += off * off;
        }
    }
    (indices, error)
}

/// The ends that fit best to the chosen steps, by least squares. `share` is the part of the second
/// end in each step.
#[inline(always)]
fn refit<const N: usize>(
    block: &Block,
    subset: &Subset,
    share: &[f32; 16],
) -> Option<[[f32; 4]; 2]> {
    let second: [f32; 16] = std::array::from_fn(|i| share[i] * subset.real[i]);
    let first: [f32; 16] = std::array::from_fn(|i| (1.0 - share[i]) * subset.real[i]);
    let (a, b, c) = (
        dot(&first, &first),
        dot(&first, &second),
        dot(&second, &second),
    );
    let whole = a * c - b * b;
    if whole < 1e-3 {
        return None;
    }
    let mut ends = [[255.0; 4]; 2];
    for channel in 0..N {
        let (x, y) = (
            dot(&first, &block.real[channel]),
            dot(&second, &block.real[channel]),
        );
        ends[0][channel] = (c * x - b * y) / whole;
        ends[1][channel] = (a * y - b * x) / whole;
    }
    Some(ends)
}

#[inline(always)]
fn fit<const N: usize>(
    block: &Block,
    subset: &Subset,
    first: &[[f32; 4]; 2],
    quantize: fn(&[[f32; 4]; 2], bool) -> Ends,
    weights: &[i16; 16],
    last: u8,
) -> Fit {
    let try_out = |ends: &[[f32; 4]; 2]| {
        let ends = quantize(ends, N == 3);
        let (indices, error) = pick::<N>(block, subset, &ends.whole, weights, last);
        Fit {
            ends,
            indices,
            error,
        }
    };
    let mut best = try_out(first);
    for _ in 0..2 {
        let share = best
            .indices
            .map(|index| f32::from(weights[usize::from(index)]) / 64.0);
        let Some(ends) = refit::<N>(block, subset, &share) else {
            break;
        };
        let next = try_out(&ends);
        if next.error >= best.error {
            break;
        }
        best = next;
    }
    best
}

#[inline(always)]
fn encode_block(texels: &[[u8; 4]; 16], has_alpha: bool) -> [u8; 16] {
    if texels.iter().all(|texel| *texel == texels[0]) {
        return encode_plain(texels[0]);
    }
    let block = Block::new(texels);
    let all = &Subset::ALL;
    if has_alpha {
        let line = line::<4>(&block, all);
        let fit = fit::<4>(&block, all, &line.ends, ends_of_mode_6, &WEIGHTS_16, 15);
        return write_mode_6(fit);
    }
    let line = line::<3>(&block, all);
    let whole = fit::<3>(&block, all, &line.ends, ends_of_mode_6, &WEIGHTS_16, 15);
    if whole.error <= GOOD_ENOUGH {
        return write_mode_6(whole);
    }
    // The border between the two halves of the line is most often the border in the picture.
    let side = (0..16).fold(0_u16, |bits, i| bits | u16::from(line.along[i] > 0.0) << i);
    let distance = |partition: &u16| {
        let far = (partition ^ side).count_ones();
        far.min(16 - far)
    };
    let nearest = (0..64).min_by_key(|n| distance(&PARTITIONS[*n]));
    let partition = nearest.unwrap_or_default();
    let halves = [!PARTITIONS[partition], PARTITIONS[partition]].map(|bits| {
        let subset = Subset::new(bits);
        let line = self::line::<3>(&block, &subset);
        fit::<3>(&block, &subset, &line.ends, ends_of_mode_1, &WEIGHTS_8, 7)
    });
    if halves[0].error + halves[1].error < whole.error {
        write_mode_1(partition, halves)
    } else {
        write_mode_6(whole)
    }
}

/// One colour, exact except for a 0 next to other values.
#[inline(always)]
fn encode_plain(texel: [u8; 4]) -> [u8; 16] {
    if texel == [0, 0, 0, 255] {
        // Mode 1 has no alpha channel and can store a 0.
        return write_mode_1(0, [PLAIN; 2]);
    }
    if texel == [0; 4] {
        return write_mode_6(PLAIN);
    }
    // Both ends are odd numbers, and step 7 lies in the middle of them.
    let low = texel.map(|value| {
        if value % 2 == 0 {
            (value / 2).saturating_sub(1)
        } else {
            value / 2
        }
    });
    let high = texel.map(|value| value / 2);
    write_mode_6(Fit {
        ends: Ends {
            stored: [low, high],
            lowest: [1; 2],
            ..Ends::default()
        },
        indices: [7; 16],
        error: 0,
    })
}

const PLAIN: Fit = Fit {
    ends: Ends {
        whole: [[0; 4]; 2],
        stored: [[0; 4]; 2],
        lowest: [0; 2],
    },
    indices: [0; 16],
    error: 0,
};

/// Fills a block from its lowest bit upwards.
#[derive(Default)]
struct Bits {
    all: u128,
    used: u32,
}

impl Bits {
    #[inline(always)]
    fn put(&mut self, value: u8, count: u32) {
        self.all |= u128::from(value) << self.used;
        self.used += count;
    }
}

impl Fit {
    /// Turns the line around when the index of `anchor` needs its highest bit, which is not
    /// stored. `last` is the highest index.
    #[inline(always)]
    fn turned_for(mut self, anchor: usize, last: u8) -> Self {
        if self.indices[anchor] > last / 2 {
            self.indices = self.indices.map(|index| last - index.min(last));
            self.ends.stored.swap(0, 1);
            self.ends.lowest.swap(0, 1);
        }
        self
    }
}

#[inline(always)]
fn write_mode_6(fit: Fit) -> [u8; 16] {
    let fit = fit.turned_for(0, 15);
    let mut bits = Bits::default();
    bits.put(1 << 6, 7);
    for c in 0..4 {
        for end in &fit.ends.stored {
            bits.put(end[c], 7);
        }
    }
    for lowest in fit.ends.lowest {
        bits.put(lowest, 1);
    }
    for (i, index) in fit.indices.into_iter().enumerate() {
        bits.put(index, if i == 0 { 3 } else { 4 });
    }
    bits.all.to_le_bytes()
}

#[inline(always)]
fn write_mode_1(partition: usize, [first, second]: [Fit; 2]) -> [u8; 16] {
    let anchor = usize::from(ANCHORS[partition]);
    let halves = [first.turned_for(0, 7), second.turned_for(anchor, 7)];
    let mut bits = Bits::default();
    bits.put(1 << 1, 2);
    bits.put(partition as u8, 6);
    for c in 0..3 {
        for end in halves.iter().flat_map(|half| &half.ends.stored) {
            bits.put(end[c], 6);
        }
    }
    for half in &halves {
        bits.put(half.ends.lowest[0], 1);
    }
    for i in 0..16 {
        let half = usize::from(PARTITIONS[partition] >> i & 1);
        let is_anchor = i == 0 || i == anchor;
        bits.put(halves[half].indices[i], if is_anchor { 2 } else { 3 });
    }
    bits.all.to_le_bytes()
}

/// A block of 8 bytes. A pixel is either opaque or not there.
#[inline(always)]
fn encode_bc1(texels: &[[u8; 4]; 16]) -> [u8; 8] {
    let there = (0..16).fold(0_u16, |bits, i| bits | u16::from(texels[i][3] >= 128) << i);
    let subset = Subset::new(there);
    // With a hole there are three steps, and the fourth number stands for the hole.
    let last = if there == u16::MAX { 3 } else { 2 };
    let block = Block::new(texels);
    let store = |ends: &[[f32; 4]; 2]| {
        ends.map(|[r, g, b, _]| {
            let part = |value: f32, most: f32| (value * (most / 255.0) + 0.5).clamp(0.0, most);
            let (r, g, b) = (
                part(r, 31.0) as u16,
                part(g, 63.0) as u16,
                part(b, 31.0) as u16,
            );
            r << 11 | g << 5 | b
        })
    };
    let whole = |ends: [u16; 2]| {
        ends.map(|end| {
            let (r, g, b) = (
                (end >> 11) as i16,
                (end >> 5 & 63) as i16,
                (end & 31) as i16,
            );
            [r << 3 | r >> 2, g << 2 | g >> 4, b << 3 | b >> 2, 255]
        })
    };
    // The steps are even enough to use the weights of the other format for the choice.
    let weights = if last == 3 {
        [0, 21, 43, 64, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
    } else {
        [0, 32, 64, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
    };
    let choose = |ends: [u16; 2]| pick::<3>(&block, &subset, &whole(ends), &weights, last);
    let mut ends = store(&line::<3>(&block, &subset).ends);
    let (mut steps, error) = choose(ends);
    let share = steps.map(|step| f32::from(step) / f32::from(last));
    if let Some(better) = refit::<3>(&block, &subset, &share).as_ref().map(store) {
        let (next, off) = choose(better);
        if off < error {
            (ends, steps) = (better, next);
        }
    }
    // The order of the two colours says how many steps there are.
    let is_wrong = if last == 3 {
        ends[0] < ends[1]
    } else {
        ends[0] > ends[1]
    };
    if is_wrong {
        ends.swap(0, 1);
        steps = steps.map(|step| last - step.min(last));
    }
    let numbers: [u32; 4] = if last == 3 {
        [0, 2, 3, 1]
    } else {
        [0, 2, 1, 3]
    };
    let is_plain = ends[0] == ends[1];
    let mut chosen = 0_u32;
    for (i, step) in steps.into_iter().enumerate() {
        let number = if there >> i & 1 == 0 {
            3
        } else if is_plain {
            0
        } else {
            numbers[usize::from(step)]
        };
        chosen |= number << (2 * i);
    }
    let [a, b] = ends[0].to_le_bytes();
    let [c, d] = ends[1].to_le_bytes();
    let [e, f, g, h] = chosen.to_le_bytes();
    [a, b, c, d, e, f, g, h]
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;
    use std::time::{Duration, Instant};

    use fm_core::{ByteSource, Limits};
    use fm_testkit::corpus;

    use super::*;
    use crate::{decode_thumb, open};

    fn picture(size: Size, color: impl Fn(u32, u32) -> [u8; 4]) -> Arc<PixelBuf> {
        let mut pixels = PixelBuf::new(PixelFormat::Rgba8, size, Alpha::Opaque).unwrap();
        for y in 0..size.height {
            for x in 0..size.width {
                let at = (y * size.width + x) as usize * 4;
                pixels.bytes_mut()[at..at + 4].copy_from_slice(&color(x, y));
            }
        }
        Arc::new(pixels)
    }

    fn thumb(name: &str, edge: u32, ctx: &DecodeCtx) -> Arc<PixelBuf> {
        let source: Arc<dyn ByteSource> = corpus(name);
        let mut opened = open(&source, Some(name), ctx).unwrap();
        decode_thumb(&mut *opened.reader, edge, ctx).unwrap().pixels
    }

    /// Of the brightness, in decibels.
    fn psnr(a: &[u8], b: &[u8]) -> f64 {
        let luma = |p: &[u8; 4]| {
            0.2126 * f64::from(p[0]) + 0.7152 * f64::from(p[1]) + 0.0722 * f64::from(p[2])
        };
        let (a, b) = (a.as_chunks::<4>().0, b.as_chunks::<4>().0);
        assert_eq!(a.len(), b.len());
        let sum: f64 = a
            .iter()
            .zip(b)
            .map(|(a, b)| (luma(a) - luma(b)).powi(2))
            .sum();
        let mean = (sum / a.len() as f64).max(1e-3);
        10.0 * (255.0 * 255.0 / mean).log10()
    }

    #[test]
    fn thumbnails_keep_their_quality() {
        let (cancel, limits) = (Cancel::new(), Limits::for_open());
        let ctx = DecodeCtx::new(&cancel, &limits);
        let size = Size::new(320, 213);
        // Steps of less than one value over many blocks, where block edges would show first.
        let sky = picture(size, |x, y| {
            let at = (y * 2 + x / 4) as f32 / 506.0;
            let mix = |a: f32, b: f32| (a + (b - a) * at).round() as u8;
            [mix(72.0, 178.0), mix(120.0, 206.0), mix(190.0, 235.0), 255]
        });
        let dark = picture(size, |x, y| {
            let value = (x + y) as f32 / 533.0 * 24.0;
            [value as u8, (value * 0.9) as u8, (value * 1.2) as u8, 255]
        });
        let mut pictures = vec![("sky", sky), ("dark", dark)];
        for name in [
            "a.jpg",
            "b.jpg",
            "adobe-rgb.jpg",
            "icc.jpg",
            "rgb.jpg",
            "gray.jpg",
            "photo.avif",
            "photo.heic",
            "photo.jxl",
            "photo.arw",
            "lossy.webp",
            "c.png",
        ] {
            pictures.push((name, thumb(name, 320, &ctx)));
        }
        let (mut report, mut all) = (String::new(), Vec::new());
        for (name, pixels) in &pictures {
            let start = Instant::now();
            let blocks = thumb_blocks(pixels, &cancel).unwrap();
            let took = start.elapsed();
            let has_alpha = pixels.alpha == Alpha::Straight;
            let start = Instant::now();
            let back = thumb_pixels(&blocks, pixels.size(), has_alpha).unwrap();
            let decoded = start.elapsed();
            let db = psnr(&opaque(pixels), &opaque(&back));
            let size = pixels.size();
            writeln!(
                report,
                "{name}: {}x{}, {db:.1} dB, encode {took:?}, decode {decoded:?}",
                size.width, size.height
            )
            .unwrap();
            all.push(db);
        }
        let mean = all.iter().sum::<f64>() / all.len() as f64;
        let worst = all.iter().copied().fold(f64::MAX, f64::min);
        writeln!(report, "mean {mean:.1} dB, worst {worst:.1} dB").unwrap();
        let gallery = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/gallery");
        std::fs::create_dir_all(&gallery).unwrap();
        std::fs::write(gallery.join("bc7.txt"), &report).unwrap();
        assert!(mean >= 40.0 && worst >= 34.0, "{report}");
    }

    /// A pixel that is not there has no colour, so it is compared in front of black.
    fn opaque(pixels: &PixelBuf) -> Vec<u8> {
        let texels = pixels.bytes().as_chunks::<4>().0.iter();
        let shown = texels
            .flat_map(|texel| texel.map(|v| (u32::from(v) * u32::from(texel[3]) / 255) as u8));
        shown.collect()
    }

    #[test]
    fn one_thumbnail_takes_a_few_milliseconds() {
        let (cancel, limits) = (Cancel::new(), Limits::for_open());
        let ctx = DecodeCtx::new(&cancel, &limits);
        let pixels = thumb("a.jpg", 320, &ctx);
        let fastest = (0..5)
            .map(|_| {
                let start = Instant::now();
                thumb_blocks(&pixels, &cancel).unwrap();
                start.elapsed()
            })
            .min();
        // The goal is 3 ms. A shared machine with checks for overflow gets more room.
        let fastest = fastest.unwrap();
        assert!(fastest < Duration::from_millis(100), "{fastest:?}");
    }

    #[test]
    fn plain_colours_and_odd_sizes_are_exact() {
        let cancel = Cancel::new();
        for color in [[0, 0, 0, 255], [255; 4], [1, 2, 3, 255], [200, 30, 20, 255]] {
            let pixels = picture(Size::new(5, 7), |_, _| color);
            let blocks = thumb_blocks(&pixels, &cancel).unwrap();
            assert_eq!(blocks.len(), 4 * 16);
            let back = thumb_pixels(&blocks, pixels.size(), false).unwrap();
            assert_eq!(back.bytes(), pixels.bytes(), "{color:?}");
        }
        assert!(thumb_pixels(&[0; 16], Size::new(5, 7), false).is_err());
    }

    #[test]
    fn a_tiny_picture_has_the_colours_and_the_holes() {
        let (cancel, limits) = (Cancel::new(), Limits::for_open());
        let ctx = DecodeCtx::new(&cancel, &limits);
        let colors = [[200, 40, 30, 255], [30, 60, 190, 255]];
        let mut pixels =
            PixelBuf::new(PixelFormat::Rgba8, Size::new(64, 32), Alpha::Straight).unwrap();
        for (i, texel) in pixels
            .bytes_mut()
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .enumerate()
        {
            let (x, y) = (i % 64, i / 64);
            *texel = if y < 16 { [0; 4] } else { colors[x / 32] };
        }
        let tiny = tiny_blocks(&Arc::new(pixels), &ctx).unwrap();
        assert_eq!(tiny.blocks.len(), 512);
        assert!(tiny.average[3].abs_diff(128) < 12, "{:?}", tiny.average);
        let texel = |x: usize, y: usize| {
            let mut out = [0; 64];
            let block = &tiny.blocks[(y / 4 * 8 + x / 4) * 8..][..8];
            bcdec_rs::bc1(block, &mut out, 16);
            let at = (y % 4 * 4 + x % 4) * 4;
            [out[at], out[at + 1], out[at + 2], out[at + 3]]
        };
        assert_eq!(texel(10, 4)[3], 0);
        for (x, color) in [(4, colors[0]), (28, colors[1])] {
            let found = texel(x, 28);
            assert!(
                found.iter().zip(color).all(|(a, b)| a.abs_diff(b) < 10),
                "{found:?}"
            );
        }
    }
}
