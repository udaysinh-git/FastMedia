//! Windows and OS/2 bitmaps, also without the file header as they are stored in icons.

use std::sync::Arc;

use bytes::Bytes;
use fm_core::{
    Alpha, ByteSource, ColorInfo, DecodeCtx, DecodeError, Decoder, DecoderCaps, DecoderId,
    FormatId, ImageInfo, ImageReader, MemorySource, Orientation, PixelFormat, Size,
};

use crate::input::{self, u16_le, u32_le};
use crate::jpeg;
use crate::linear::zeroed;
use crate::png::Png;
use crate::profile::MAX_PROFILE;
use crate::rows::{ReadRow, RowFile, RowReader, Shape, cut_off, part, still};

const FORMAT: FormatId = FormatId::Bmp;

pub struct Bmp;

impl Decoder for Bmp {
    fn id(&self) -> DecoderId {
        DecoderId("bmp.own")
    }

    fn formats(&self) -> &'static [FormatId] {
        &[FORMAT]
    }

    fn caps(&self) -> DecoderCaps {
        DecoderCaps::empty()
    }

    fn open(
        &self,
        src: Arc<dyn ByteSource>,
        ctx: &DecodeCtx,
    ) -> Result<Box<dyn ImageReader>, DecodeError> {
        let bytes = input::read_whole(&*src, ctx)?;
        let pixels = u32_le(&bytes, 10).ok_or_else(cut_off)?;
        // A whole JPEG or PNG in place of the pixels. OS/2 uses the same numbers for other things.
        let head = [14, 30].map(|at| u32_le(&bytes, at).unwrap_or(0));
        let inner = bytes.slice(bytes.len().min(pixels as usize)..);
        match head {
            [40 | 108 | 124, 4] => {
                return jpeg::embedded(inner, Vec::new(), FORMAT, Orientation::Normal, ctx);
            }
            [40 | 108 | 124, 5] => return Png.open(Arc::new(MemorySource::new(inner)), ctx),
            _ => {}
        }
        Ok(Box::new(parse(bytes, 14, Some(pixels), ctx)?))
    }
}

type Palette = Box<[[u8; 4]; 256]>;

pub struct BmpFile {
    bytes: Bytes,
    size: Size,
    bottom_up: bool,
    pixels: usize,
    stride: usize,
    coding: Coding,
    /// Position of the mask of an icon, one bit per pixel. A set bit is transparent.
    mask: Option<usize>,
}

enum Coding {
    /// Indexes with this many bits.
    Indexed(usize, Palette),
    Rle {
        four_bits: bool,
        palette: Palette,
    },
    /// Runs of whole pixels, as OS/2 writes them.
    Rle24,
    /// Blue, green, red and in some files a fourth byte.
    Bytes {
        per_pixel: usize,
        has_alpha: bool,
    },
    Masks {
        per_pixel: usize,
        channels: [Channel; 4],
    },
}

/// The bits of a pixel that belong to one channel.
struct Channel {
    shift: u32,
    mask: u32,
    /// Values with up to 8 bits spread over 0 to 255.
    table: Vec<u8>,
}

impl Channel {
    /// A channel without bits always gives `missing`.
    fn new(mask: u32, missing: u8) -> Self {
        if mask == 0 {
            return Self {
                shift: 0,
                mask: 0,
                table: vec![missing],
            };
        }
        let bits = 32 - mask.leading_zeros() - mask.trailing_zeros();
        // Of longer channels only the upper 8 bits count.
        let used = bits.min(8);
        let max = (1_u32 << used) - 1;
        let spread = |value| ((value * 255 + max / 2) / max) as u8;
        Self {
            shift: mask.trailing_zeros() + bits - used,
            mask: max,
            table: (0..=max).map(spread).collect(),
        }
    }

    fn get(&self, pixel: u32) -> u8 {
        self.table[((pixel >> self.shift) & self.mask) as usize]
    }
}

/// Reads the header at `header`. `pixels` is where the file header says that the pixels start.
/// Without a file header the bitmap belongs to an icon, and its height counts the mask too.
pub fn parse(
    bytes: Bytes,
    header: usize,
    pixels: Option<u32>,
    ctx: &DecodeCtx,
) -> Result<RowReader<BmpFile>, DecodeError> {
    let is_icon = pixels.is_none();
    let word = |at: usize| u16_le(&bytes, header + at).ok_or_else(cut_off);
    let long = |at: usize| u32_le(&bytes, header + at).ok_or_else(cut_off);
    let header_len = long(0)? as usize;
    let (width, height, bits, compression, colors) = match header_len {
        12 => (word(4)?.into(), word(6)?.into(), word(10)?, 0, 0),
        16 => (long(4)? as i32, long(8)? as i32, word(14)?, 0, 0),
        40 | 52 | 56 | 64 | 108 | 124 => (
            long(4)? as i32,
            long(8)? as i32,
            word(14)?,
            long(16)?,
            long(32)?,
        ),
        _ => {
            let detail = format!("a header of {header_len} bytes");
            return Err(DecodeError::unsupported(FORMAT, detail));
        }
    };
    let bottom_up = height > 0;
    let rows = height.unsigned_abs() / if is_icon { 2 } else { 1 };
    let size = Size::new(width.unsigned_abs(), rows);
    if width <= 0 || rows == 0 {
        return Err(DecodeError::damaged("the picture has no pixels"));
    }
    ctx.limits.check_side(size)?;

    // Masks follow the short header and are a part of the longer ones.
    let extra = match (header_len, compression) {
        (40, 3) => 12,
        (40, 6) => 16,
        _ => 0,
    };
    let palette_start = header + header_len + extra;
    let entry_len = if header_len == 12 { 3 } else { 4 };
    let palette_len = match (bits, colors) {
        (1..=8, 0) => 1 << bits,
        (1..=8, colors) => (colors as usize).min(1 << bits),
        _ => 0,
    };
    let palette = || {
        let mut palette = Box::new([[0, 0, 0, 255]; 256]);
        let stored = bytes.get(palette_start..).unwrap_or_default();
        let stored = stored.chunks_exact(entry_len).take(palette_len);
        for (color, stored) in palette.iter_mut().zip(stored) {
            *color = [stored[2], stored[1], stored[0], 255];
        }
        palette
    };
    let palette_end = palette_start + palette_len * entry_len;
    let pixels = match pixels {
        Some(start) if start as usize >= header + header_len => start as usize,
        _ => palette_end,
    };
    let stride = (u64::from(size.width) * u64::from(bits)).div_ceil(32) * 4;
    let stride = usize::try_from(stride).map_err(|_| cut_off())?;
    if pixels >= bytes.len() {
        return Err(cut_off());
    }

    let coding = match (compression, bits) {
        (0, 1 | 2 | 4 | 8) => Coding::Indexed(bits.into(), palette()),
        (1, 8) if bottom_up => Coding::Rle {
            four_bits: false,
            palette: palette(),
        },
        (2, 4) if bottom_up => Coding::Rle {
            four_bits: true,
            palette: palette(),
        },
        (4, 24) if bottom_up && header_len == 64 => Coding::Rle24,
        (0, 16) => Coding::masks(2, [0x7c00, 0x03e0, 0x001f, 0]),
        (0, 24) => Coding::Bytes {
            per_pixel: 3,
            has_alpha: false,
        },
        // The fourth byte has a meaning in icons only.
        (0, 32) => Coding::Bytes {
            per_pixel: 4,
            has_alpha: is_icon,
        },
        (3 | 6, 16 | 32) => {
            let has_alpha_mask = header_len >= 56 && header_len != 64 || extra == 16;
            let alpha = if has_alpha_mask { long(52)? } else { 0 };
            let masks = [long(40)?, long(44)?, long(48)?, alpha];
            match masks {
                [0xff_0000, 0xff00, 0xff, 0 | 0xff00_0000] if bits == 32 => Coding::Bytes {
                    per_pixel: 4,
                    has_alpha: alpha != 0,
                },
                _ => Coding::masks(usize::from(bits / 8), masks),
            }
        }
        _ => {
            let detail = format!("compression {compression} with {bits} bits per pixel");
            return Err(DecodeError::unsupported(FORMAT, detail));
        }
    };

    let color = if header_len >= 108 {
        named_color(&bytes, header)
    } else {
        None
    };
    let mut file = BmpFile {
        bytes,
        size,
        bottom_up,
        pixels,
        stride,
        coding,
        mask: None,
    };
    let has_alpha = file.has_alpha();
    if is_icon && !has_alpha {
        file.mask = stride
            .checked_mul(rows as usize)
            .and_then(|len| pixels.checked_add(len));
    }
    let alpha = if has_alpha || is_icon {
        Alpha::Straight
    } else {
        Alpha::Opaque
    };
    Ok(RowReader {
        info: ImageInfo {
            color_assumed: color.is_none(),
            color: color.unwrap_or(ColorInfo::Srgb),
            ..still(FORMAT, size, alpha)
        },
        shape: Shape {
            bottom_up,
            ..Shape::new(PixelFormat::Rgba8)
        },
        file,
    })
}

/// The colour space of the headers of version 4 and 5.
fn named_color(bytes: &Bytes, header: usize) -> Option<ColorInfo> {
    match &u32_le(bytes, header + 56)?.to_be_bytes() {
        // "Win " is the colour space of the system, which is sRGB as well.
        b"sRGB" | b"Win " => Some(ColorInfo::Srgb),
        b"MBED" => {
            let start = header.checked_add(u32_le(bytes, header + 112)? as usize)?;
            let len = u32_le(bytes, header + 116)?;
            if u64::from(len) > MAX_PROFILE {
                return None;
            }
            let profile = bytes.get(start..start.checked_add(len as usize)?)?;
            Some(ColorInfo::icc(profile))
        }
        _ => None,
    }
}

impl Coding {
    fn masks(per_pixel: usize, [red, green, blue, alpha]: [u32; 4]) -> Self {
        Self::Masks {
            per_pixel,
            channels: [
                Channel::new(red, 0),
                Channel::new(green, 0),
                Channel::new(blue, 0),
                Channel::new(alpha, 255),
            ],
        }
    }
}

impl BmpFile {
    /// Many programs announce an alpha channel and leave it at zero, which means opaque.
    fn has_alpha(&mut self) -> bool {
        let stored = &self.bytes[self.pixels..];
        let alpha_bits = match &self.coding {
            Coding::Bytes {
                per_pixel: 4,
                has_alpha: true,
            } => 0xff00_0000,
            Coding::Masks { channels, .. } if channels[3].mask != 0 => {
                channels[3].mask << channels[3].shift
            }
            _ => return false,
        };
        let len = self.stride.saturating_mul(self.size.height as usize);
        let stored = &stored[..len.min(stored.len())];
        match &mut self.coding {
            Coding::Masks {
                per_pixel: 2,
                channels,
            } => {
                let mut pixels = stored.as_chunks().0.iter().map(|p| u16::from_le_bytes(*p));
                let used = pixels.any(|p| u32::from(p) & alpha_bits != 0);
                if !used {
                    channels[3] = Channel::new(0, 255);
                }
                used
            }
            coding => {
                let mut pixels = stored.as_chunks().0.iter().map(|p| u32::from_le_bytes(*p));
                let used = pixels.any(|p| p & alpha_bits != 0);
                match coding {
                    Coding::Bytes { has_alpha, .. } => *has_alpha = used,
                    Coding::Masks { channels, .. } if !used => channels[3] = Channel::new(0, 255),
                    _ => {}
                }
                used
            }
        }
    }

    /// Row `y` of a table that starts at `start`, with the row order of the file.
    fn stored_row(&self, start: usize, stride: usize, len: usize, y: u32) -> Option<&[u8]> {
        let index = if self.bottom_up {
            self.size.height - 1 - y
        } else {
            y
        };
        let start = start.checked_add(stride.checked_mul(index as usize)?)?;
        self.bytes.get(start..start.checked_add(len)?)
    }

    fn apply_mask(&self, y: u32, out: &mut [u8]) {
        let width = self.size.width as usize;
        let Some(start) = self.mask else { return };
        // Icons without a complete mask are opaque.
        let Some(mask) = self.stored_row(start, width.div_ceil(32) * 4, width.div_ceil(8), y)
        else {
            return;
        };
        for (x, pixel) in out.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            if mask[x / 8] & (0x80 >> (x % 8)) != 0 {
                *pixel = [0; 4];
            }
        }
    }

    fn convert(&self, row: &[u8], out: &mut [u8]) {
        let out = out.as_chunks_mut::<4>().0.iter_mut();
        match &self.coding {
            Coding::Indexed(8, palette) => {
                for (out, index) in out.zip(row) {
                    *out = palette[usize::from(*index)];
                }
            }
            Coding::Indexed(bits, palette) => {
                let per_byte = 8 / bits;
                for (x, out) in out.enumerate() {
                    let shift = 8 - bits - x % per_byte * bits;
                    let index = row[x / per_byte] >> shift & ((1 << bits) - 1);
                    *out = palette[usize::from(index)];
                }
            }
            Coding::Bytes {
                per_pixel,
                has_alpha,
            } => {
                for (out, stored) in out.zip(row.chunks_exact(*per_pixel)) {
                    let alpha = if *has_alpha { stored[3] } else { 255 };
                    *out = [stored[2], stored[1], stored[0], alpha];
                }
            }
            Coding::Masks {
                per_pixel,
                channels: [red, green, blue, alpha],
            } => {
                for (out, stored) in out.zip(row.chunks_exact(*per_pixel)) {
                    let pixel = stored
                        .iter()
                        .rev()
                        .fold(0, |pixel, byte| pixel << 8 | u32::from(*byte));
                    *out = [red, green, blue, alpha].map(|channel| channel.get(pixel));
                }
            }
            Coding::Rle { .. } | Coding::Rle24 => {}
        }
    }
}

impl RowFile for BmpFile {
    fn rows(&self) -> Result<ReadRow<'_>, DecodeError> {
        let width = self.size.width as usize;
        let packed = match &self.coding {
            Coding::Rle { four_bits, palette } => {
                Some((if *four_bits { 4 } else { 8 }, Some(palette)))
            }
            Coding::Rle24 => Some((24, None)),
            _ => None,
        };
        if let Some((bits, palette)) = packed {
            let mut runs = Runs {
                bytes: part(&self.bytes, self.pixels, self.bytes.len() - self.pixels)?,
                at: 0,
                bits,
                x: 0,
                skip: 0,
                ended: false,
            };
            let mut values = zeroed::<[u8; 3]>(width)?;
            return Ok(Box::new(move |y, out| {
                values.fill([0; 3]);
                runs.read_row(&mut values)?;
                for (out, value) in out.as_chunks_mut().0.iter_mut().zip(&values) {
                    *out = match palette {
                        Some(palette) => palette[usize::from(value[0])],
                        None => [value[2], value[1], value[0], 255],
                    };
                }
                self.apply_mask(y, out);
                Ok(())
            }));
        }
        let bits = match &self.coding {
            Coding::Indexed(bits, _) => *bits,
            Coding::Bytes { per_pixel, .. } | Coding::Masks { per_pixel, .. } => per_pixel * 8,
            Coding::Rle { .. } | Coding::Rle24 => 0,
        };
        let len = (width * bits).div_ceil(8);
        Ok(Box::new(move |y, out| {
            let row = self.stored_row(self.pixels, self.stride, len, y);
            self.convert(row.ok_or_else(cut_off)?, out);
            self.apply_mask(y, out);
            Ok(())
        }))
    }
}

/// The run length coding of pictures with 4, 8 and 24 bits.
struct Runs<'a> {
    bytes: &'a [u8],
    at: usize,
    bits: u8,
    x: usize,
    /// Rows until the one in which the next pixels lie.
    skip: u8,
    ended: bool,
}

impl Runs<'_> {
    fn next(&mut self) -> Result<u8, DecodeError> {
        let byte = self.bytes.get(self.at).copied().ok_or_else(cut_off)?;
        self.at += 1;
        Ok(byte)
    }

    /// An index or two of them in the first byte, or blue, green and red.
    fn value(&mut self) -> Result<[u8; 3], DecodeError> {
        let first = self.next()?;
        Ok(if self.bits == 24 {
            [first, self.next()?, self.next()?]
        } else {
            [first, 0, 0]
        })
    }

    /// Fills the pixels that the file sets.
    fn read_row(&mut self, row: &mut [[u8; 3]]) -> Result<(), DecodeError> {
        self.skip = self.skip.saturating_sub(1);
        if self.ended || self.skip > 0 {
            return Ok(());
        }
        loop {
            let count = self.next()?;
            if count > 0 {
                let value = self.value()?;
                (0..count).for_each(|i| self.put(row, value, i));
                continue;
            }
            match self.next()? {
                0 => {
                    self.x = 0;
                    return Ok(());
                }
                1 => {
                    self.ended = true;
                    return Ok(());
                }
                2 => {
                    self.x += usize::from(self.next()?);
                    self.skip = self.next()?;
                    if self.skip > 0 {
                        return Ok(());
                    }
                }
                count => {
                    let start = self.at;
                    let mut value = [0; 3];
                    for i in 0..count {
                        if self.bits != 4 || i % 2 == 0 {
                            value = self.value()?;
                        }
                        self.put(row, value, i);
                    }
                    // Literal pixels fill whole words.
                    self.at += (self.at - start) % 2;
                }
            }
        }
    }

    /// Pixel `i` of a run. Those behind the end of the row are dropped.
    fn put(&mut self, row: &mut [[u8; 3]], value: [u8; 3], i: u8) {
        if let Some(pixel) = row.get_mut(self.x) {
            *pixel = match self.bits {
                4 => [nibble(value[0], i), 0, 0],
                _ => value,
            };
        }
        self.x += 1;
    }
}

/// The upper half of a byte is the first pixel.
fn nibble(byte: u8, index: u8) -> u8 {
    if index % 2 == 0 { byte >> 4 } else { byte & 15 }
}

#[cfg(test)]
mod tests {
    use fm_core::{Decoded, Target};

    use super::*;
    use crate::rows::tests::decode;

    fn file(size: [i32; 2], bits: u16, compression: u32, tail: &[u8], pixels: &[u8]) -> Vec<u8> {
        let mut header = 40_u32.to_le_bytes().to_vec();
        header.extend(size.iter().flat_map(|side| side.to_le_bytes()));
        header.extend([1, 0]);
        header.extend(bits.to_le_bytes());
        header.extend(compression.to_le_bytes());
        header.extend([0; 20]);
        header.extend(tail);
        let mut file = b"BM\0\0\0\0\0\0\0\0".to_vec();
        file.extend((14 + header.len() as u32).to_le_bytes());
        file.extend(header);
        file.extend(pixels);
        file
    }

    fn open(file: Vec<u8>) -> Result<Decoded, DecodeError> {
        decode(&Bmp, file, Target::Full)
    }

    /// Red channel of every pixel.
    fn reds(file: Vec<u8>) -> Vec<u8> {
        let decoded = open(file).unwrap();
        decoded.base.bytes().iter().step_by(4).copied().collect()
    }

    /// Color `i` has red `i`.
    fn palette(len: u8) -> Vec<u8> {
        (0..len).flat_map(|i| [0, 0, i, 0]).collect()
    }

    #[test]
    fn rows_run_from_bottom_to_top_unless_the_height_is_negative() {
        let pixels = [3, 2, 1, 0, 6, 5, 4, 0];
        let up = open(file([1, 2], 24, 0, b"", &pixels)).unwrap();
        assert_eq!(up.base.bytes(), [4, 5, 6, 255, 1, 2, 3, 255]);
        assert_eq!(up.base.alpha, Alpha::Opaque);
        let down = open(file([1, -2], 24, 0, b"", &pixels)).unwrap();
        assert_eq!(down.base.bytes(), [1, 2, 3, 255, 4, 5, 6, 255]);
    }

    #[test]
    fn small_indexes_start_at_the_upper_bits() {
        let four = file([3, 1], 4, 0, &palette(16), &[0x1f, 0x20, 0, 0]);
        assert_eq!(reds(four), [1, 15, 2]);
        let two = file([5, 1], 2, 0, &palette(4), &[0b0001_1011, 0x80, 0, 0]);
        assert_eq!(reds(two), [0, 1, 2, 3, 2]);
        let one = file([3, 1], 1, 0, &palette(2), &[0b1010_0000, 0, 0, 0]);
        assert_eq!(reds(one), [1, 0, 1]);
    }

    #[test]
    fn channels_of_any_width_fill_the_range() {
        let pixels = [0xff, 0x7f, 0, 0x7c];
        let default = open(file([2, 1], 16, 0, b"", &pixels)).unwrap();
        assert_eq!(default.base.bytes(), [255, 255, 255, 255, 255, 0, 0, 255]);

        // Ten bits per channel.
        let masks = [0x3ff0_0000_u32, 0x000f_fc00, 0x3ff].map(u32::to_le_bytes);
        let pixel = (1023_u32 << 20 | 512 << 10).to_le_bytes();
        let deep = open(file([1, 1], 32, 3, masks.as_flattened(), &pixel)).unwrap();
        assert_eq!(deep.base.bytes(), [255, 128, 0, 255]);
    }

    #[test]
    fn an_empty_alpha_channel_is_opaque() {
        let masks = [0xff_0000_u32, 0xff00, 0xff, 0xff00_0000].map(u32::to_le_bytes);
        let with = |alpha| {
            let pixels = [3, 2, 1, 0, 3, 2, 1, alpha];
            open(file([2, 1], 32, 6, masks.as_flattened(), &pixels)).unwrap()
        };
        let used = with(9);
        assert_eq!(used.base.alpha, Alpha::Straight);
        assert_eq!(used.base.bytes(), [1, 2, 3, 0, 1, 2, 3, 9]);
        let empty = with(0);
        assert_eq!(empty.base.alpha, Alpha::Opaque);
        assert_eq!(empty.base.bytes(), [1, 2, 3, 255, 1, 2, 3, 255]);
    }

    #[test]
    fn run_length_coding() {
        #[rustfmt::skip]
        let runs = [
            2, 7,                   // two pixels with 7
            0, 3, 1, 2, 3, 0,       // three literal pixels and a byte to fill up
            0, 0,
            0, 2, 1, 2,             // one to the right and two up
            1, 9, 200, 8,           // the second run is longer than the row
            0, 1,
        ];
        let found = reds(file([5, 4], 8, 1, &palette(16), &runs));
        #[rustfmt::skip]
        assert_eq!(found, [
            0, 9, 8, 8, 8,
            0, 0, 0, 0, 0,
            0, 0, 0, 0, 0,
            7, 7, 1, 2, 3,
        ]);

        let runs = [3, 0x12, 0, 3, 0x34, 0x50, 0, 1];
        let found = reds(file([6, 1], 4, 2, &palette(16), &runs));
        assert_eq!(found, [1, 2, 1, 3, 4, 5]);
    }

    #[test]
    fn runs_of_whole_pixels() {
        #[rustfmt::skip]
        let runs = [
            2, 3, 2, 1,             // two pixels
            0, 3, 6, 5, 4, 9, 8, 7, 12, 11, 10, 0,
            0, 1,
        ];
        // The header of OS/2 has 24 bytes more.
        let mut file = file([5, 1], 24, 4, &[0; 24], &runs);
        file[14] = 64;
        #[rustfmt::skip]
        assert_eq!(open(file).unwrap().base.bytes(), [
            1, 2, 3, 255, 1, 2, 3, 255, 4, 5, 6, 255, 7, 8, 9, 255, 10, 11, 12, 255,
        ]);
    }

    #[test]
    fn a_picture_in_place_of_the_pixels() {
        for (compression, name) in [(4, "a.jpg"), (5, "c.png")] {
            let inner = fm_testkit::corpus_bytes(name);
            let found = open(file([5, 5], 0, compression, b"", &inner)).unwrap();
            assert!(found.base.width > 5, "{name}");
        }
    }

    #[test]
    fn a_cut_file_keeps_the_lower_rows() {
        let whole = file([1, 2], 24, 0, b"", &[3, 2, 1, 0, 6, 5, 4, 0]);
        let result = open(whole[..whole.len() - 4].to_vec());
        let Err(DecodeError::Damaged {
            partial: Some(partial),
            ..
        }) = result
        else {
            panic!("no partial picture: {result:?}");
        };
        assert_eq!(partial.base.bytes(), [0, 0, 0, 0, 1, 2, 3, 255]);
    }

    #[test]
    fn unusual_headers_are_errors() {
        let empty = open(file([0, 5], 24, 0, b"", &[0; 8]));
        assert!(matches!(empty, Err(DecodeError::Damaged { .. })));
        let huffman = open(file([5, 5], 1, 3, b"", &[0; 8]));
        assert!(matches!(huffman, Err(DecodeError::Unsupported { .. })));
        let lowest = open(file([1, i32::MIN], 24, 0, b"", &[0; 8]));
        assert!(matches!(lowest, Err(DecodeError::TooLarge { .. })));
    }
}
