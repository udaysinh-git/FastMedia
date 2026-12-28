//! Photoshop files: the finished picture that they keep beside the layers.

use std::io::{ErrorKind, Read};
use std::sync::Arc;

use bytes::Bytes;
use flate2::read::ZlibDecoder;
use fm_color::Ink;
use fm_core::{
    Alpha, ByteSource, ColorInfo, DecodeCtx, DecodeError, DecodeReq, Decoded, Decoder, DecoderCaps,
    DecoderId, FormatId, ImageInfo, ImageReader, MemorySource, PixelBuf, PixelFormat, Quality,
    Size, Target,
};

use crate::input::{self, Parts};
use crate::jpeg::ZuneJpeg;
use crate::linear::{to_half, zeroed};
use crate::profile::{self, is_gray, is_rgb};
use crate::rows::{cut_off, decode_whole, no_regions, part, spoiled, still};

const FORMAT: FormatId = FormatId::Psd;

pub struct Psd;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Mode {
    /// One bit, 1 is black.
    Bitmap,
    Gray,
    Indexed,
    Rgb,
    /// Stored as light, so 0 is full ink.
    Cmyk,
    Lab,
}

impl Mode {
    fn colors(self) -> usize {
        match self {
            Self::Bitmap | Self::Gray | Self::Indexed => 1,
            Self::Rgb | Self::Lab => 3,
            Self::Cmyk => 4,
        }
    }
}

impl Decoder for Psd {
    fn id(&self) -> DecoderId {
        DecoderId("psd.composite")
    }

    fn formats(&self) -> &'static [FormatId] {
        &[FORMAT]
    }

    fn caps(&self) -> DecoderCaps {
        DecoderCaps::PREVIEW
    }

    fn open(
        &self,
        src: Arc<dyn ByteSource>,
        ctx: &DecodeCtx,
    ) -> Result<Box<dyn ImageReader>, DecodeError> {
        let parts = Parts::new(&*src, ctx)?;
        let get = |at: u64, len: usize| parts.part(at, len)?.ok_or_else(cut_off);
        let head = get(0, 26)?;
        let is_large = match (&head[..4], short(&head, 4)) {
            (b"8BPS", 1) => false,
            (b"8BPS", 2) => true,
            _ => return Err(DecodeError::unsupported(FORMAT, "an unknown version")),
        };
        let channels = usize::from(short(&head, 12));
        let size = Size::new(long(&head, 18), long(&head, 14));
        if size.is_empty() {
            return Err(DecodeError::damaged("the picture has no pixels"));
        }
        ctx.limits.check_side(size)?;
        let bits = short(&head, 22);
        let mode = match short(&head, 24) {
            0 => Mode::Bitmap,
            // Duotone keeps its inks to itself, and other programs show it as gray too.
            1 | 8 => Mode::Gray,
            2 => Mode::Indexed,
            3 => Mode::Rgb,
            4 => Mode::Cmyk,
            9 => Mode::Lab,
            other => {
                return Err(DecodeError::unsupported(FORMAT, format!("mode {other}")));
            }
        };
        let is_known = match bits {
            1 => mode == Mode::Bitmap,
            8 => mode != Mode::Bitmap,
            16 => !matches!(mode, Mode::Bitmap | Mode::Indexed),
            32 => matches!(mode, Mode::Gray | Mode::Rgb),
            _ => false,
        };
        if !is_known {
            let detail = format!("{bits} bits in mode {mode:?}");
            return Err(DecodeError::unsupported(FORMAT, detail));
        }
        if channels < mode.colors() {
            return Err(DecodeError::damaged("channels are missing"));
        }

        let mut at = 26;
        let palette = get(at + 4, long(&get(at, 4)?, 0).min(1 << 16) as usize)?;
        at += 4 + u64::from(long(&get(at, 4)?, 0));
        let resources = u64::from(long(&get(at, 4)?, 0));
        let found = resources_at(&parts, at + 4, resources)?;
        at += 4 + resources;
        // The layers. Their number is negative when the picture has transparent parts.
        let (width, layers) = if is_large {
            (8, long_long(&get(at, 8)?))
        } else {
            (4, u64::from(long(&get(at, 4)?, 0)))
        };
        at += width;
        let count = if layers > width + 2 {
            parts.part(at + width, 2)?
        } else {
            None
        };
        let is_transparent = count.is_some_and(|count| short(&count, 0) >= 0x8000);
        at = at.saturating_add(layers);

        let has_alpha = is_transparent && channels > mode.colors();
        let alpha = if has_alpha {
            Alpha::Straight
        } else {
            Alpha::Opaque
        };
        let ink = found.profile.as_deref().filter(|_| mode == Mode::Cmyk);
        let ink = ink.and_then(profile::ink);
        let profile = found.profile.filter(|p| match mode {
            Mode::Rgb => is_rgb(p),
            Mode::Gray => is_gray(p),
            _ => false,
        });
        let color = match profile {
            Some(profile) => Some(ColorInfo::icc(profile.to_vec())),
            None if ink.is_some() => Some(ColorInfo::DisplayP3),
            None if bits == 32 => Some(ColorInfo::Cicp {
                primaries: 1,
                transfer: 8,
                matrix: 0,
                full_range: true,
            }),
            None => None,
        };
        let info = ImageInfo {
            bits_per_channel: bits.clamp(8, 16) as u8,
            color_assumed: color.is_none(),
            color: color.unwrap_or(ColorInfo::Srgb),
            ..still(FORMAT, size, alpha)
        };
        drop(parts);
        Ok(Box::new(PsdReader {
            src,
            info,
            mode,
            bits,
            channels,
            is_large,
            palette,
            ink,
            pixels: at,
            thumbnail: found.thumbnail,
            is_finished: !found.only_layers,
        }))
    }
}

#[derive(Default)]
struct Resources {
    profile: Option<Bytes>,
    thumbnail: Option<Bytes>,
    /// Photoshop was told not to add the finished picture, and left a blank one.
    only_layers: bool,
}

fn resources_at(parts: &Parts, start: u64, len: u64) -> Result<Resources, DecodeError> {
    const PROFILE: u16 = 1039;
    const THUMBNAIL: u16 = 1036;
    /// A version with 4 bytes, then whether there is a finished picture.
    const VERSION: u16 = 1057;
    /// In front of the JPEG stand its size and other numbers that it has itself.
    const THUMBNAIL_HEAD: usize = 28;
    let mut found = Resources::default();
    let end = start + len;
    let mut at = start;
    while at + 12 <= end {
        let Some(head) = parts.part(at, 7)?.filter(|head| &head[..4] == b"8BIM") else {
            break;
        };
        let id = short(&head, 4);
        // A name with its length in front, filled up to an even number.
        at += 6 + (u64::from(head[6]) + 1).next_multiple_of(2);
        let Some(size) = parts.part(at, 4)? else {
            break;
        };
        let size = long(&size, 0);
        at += 4;
        if (id == PROFILE || id == THUMBNAIL) && at + u64::from(size) <= end {
            let data = parts.part(at, size as usize)?;
            if id == PROFILE {
                found.profile = data;
            } else {
                found.thumbnail = data
                    .filter(|data| data.len() > THUMBNAIL_HEAD)
                    .map(|data| data.slice(THUMBNAIL_HEAD..));
            }
        }
        if id == VERSION && size > 4 {
            let data = parts.part(at, 5)?;
            found.only_layers = data.is_some_and(|data| data[4] == 0);
        }
        at += u64::from(size).next_multiple_of(2);
    }
    Ok(found)
}

struct PsdReader {
    src: Arc<dyn ByteSource>,
    info: ImageInfo,
    mode: Mode,
    bits: u16,
    channels: usize,
    /// The format for more than 30,000 pixels has wider numbers.
    is_large: bool,
    /// 256 values each of red, green and blue.
    palette: Bytes,
    /// For CMYK with a profile.
    ink: Option<Ink>,
    /// Where the finished picture starts.
    pixels: u64,
    thumbnail: Option<Bytes>,
    is_finished: bool,
}

fn short(bytes: &[u8], at: usize) -> u16 {
    let bytes = bytes.get(at..).and_then(|b| b.first_chunk()).copied();
    u16::from_be_bytes(bytes.unwrap_or_default())
}

fn long(bytes: &[u8], at: usize) -> u32 {
    let bytes = bytes.get(at..).and_then(|b| b.first_chunk()).copied();
    u32::from_be_bytes(bytes.unwrap_or_default())
}

fn long_long(bytes: &[u8]) -> u64 {
    u64::from_be_bytes(bytes.first_chunk().copied().unwrap_or_default())
}

/// The rows of all channels, one channel after the other.
struct Planes {
    bytes: Bytes,
    /// Where each row starts, for packed rows. Otherwise they have the same length.
    starts: Option<Vec<usize>>,
    row_bytes: usize,
}

impl Planes {
    fn read(&self, row: usize, out: &mut [u8]) -> Result<(), DecodeError> {
        let Some(starts) = &self.starts else {
            let at = row.checked_mul(self.row_bytes).ok_or_else(cut_off)?;
            out.copy_from_slice(part(&self.bytes, at, self.row_bytes)?);
            return Ok(());
        };
        let packed = part(&self.bytes, starts[row], starts[row + 1] - starts[row])?;
        unpack(packed, out);
        Ok(())
    }
}

/// PackBits. A row that is too short stays black at its end.
fn unpack(mut packed: &[u8], mut out: &mut [u8]) {
    while let [head, rest @ ..] = packed {
        let count = usize::from(*head);
        let used = match *head {
            0..=127 => {
                let count = (count + 1).min(rest.len()).min(out.len());
                out[..count].copy_from_slice(&rest[..count]);
                out = &mut out[count..];
                count
            }
            128 => 0,
            _ => {
                let Some(value) = rest.first() else { return };
                let count = (257 - count).min(out.len());
                out[..count].fill(*value);
                out = &mut out[count..];
                1
            }
        };
        if out.is_empty() {
            return;
        }
        packed = &rest[used..];
    }
}

/// Each value of a packed row was stored as the difference to the one on its left. Floats have the
/// first bytes of all values first, then the second bytes and so on.
fn undo_differences(row: &mut [u8], bits: u16) {
    if bits == 16 {
        let mut last = 0_u16;
        for value in row.as_chunks_mut().0 {
            last = last.wrapping_add(u16::from_be_bytes(*value));
            *value = last.to_be_bytes();
        }
        return;
    }
    let mut last = 0_u8;
    for value in &mut *row {
        last = last.wrapping_add(*value);
        *value = last;
    }
    if bits == 32 {
        let split = row.to_vec();
        let width = row.len() / 4;
        for (x, value) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            *value = [0, 1, 2, 3].map(|byte| split[byte * width + x]);
        }
    }
}

impl PsdReader {
    fn planes(&self, ctx: &DecodeCtx) -> Result<Planes, DecodeError> {
        // Only from here on, since the layers in front can be a hundred times larger.
        let bytes = match self.src.whole() {
            Some(whole) => whole.slice(whole.len().min(self.pixels as usize)..),
            None => {
                let rest = self.src.len().unwrap_or(0).saturating_sub(self.pixels);
                ctx.limits.check_input(rest)?;
                let mut bytes = zeroed::<u8>(rest as usize)?;
                let count = input::fill(&*self.src, self.pixels, &mut bytes, ctx)?;
                bytes.truncate(count);
                bytes.into()
            }
        };
        let row_bytes = (self.info.size.width as usize * usize::from(self.bits)).div_ceil(8);
        let rows = self.info.size.height as usize * self.channels;
        let data = bytes.slice(bytes.len().min(2)..);
        match short(&bytes, 0) {
            0 => Ok(Planes {
                bytes: data,
                starts: None,
                row_bytes,
            }),
            1 => {
                let width = if self.is_large { 4 } else { 2 };
                let table = rows.checked_mul(width).ok_or_else(cut_off)?;
                let lengths = part(&data, 0, table)?;
                let mut starts = zeroed::<usize>(rows + 1)?;
                starts[0] = table;
                for (i, length) in lengths.chunks_exact(width).enumerate() {
                    let length = if self.is_large {
                        long(length, 0) as usize
                    } else {
                        usize::from(short(length, 0))
                    };
                    starts[i + 1] = starts[i].saturating_add(length);
                }
                Ok(Planes {
                    bytes: data,
                    starts: Some(starts),
                    row_bytes,
                })
            }
            packing @ (2 | 3) => {
                let len = rows.checked_mul(row_bytes).ok_or_else(cut_off)?;
                ctx.limits.check_output(len as u64)?;
                let mut unpacked = zeroed::<u8>(len)?;
                let mut file = ZlibDecoder::new(&data[..]);
                for row in unpacked.chunks_exact_mut(row_bytes) {
                    ctx.check()?;
                    file.read_exact(row).map_err(|error| match error.kind() {
                        ErrorKind::UnexpectedEof => cut_off(),
                        _ => spoiled(error),
                    })?;
                    if packing == 3 {
                        undo_differences(row, self.bits);
                    }
                }
                Ok(Planes {
                    bytes: unpacked.into(),
                    starts: None,
                    row_bytes,
                })
            }
            other => {
                let detail = format!("compression {other}");
                Err(DecodeError::unsupported(FORMAT, detail))
            }
        }
    }

    fn format(&self) -> PixelFormat {
        match self.bits {
            16 => PixelFormat::Rgba16,
            32 => PixelFormat::Rgba16F,
            _ => PixelFormat::Rgba8,
        }
    }

    fn whole(&self, ctx: &DecodeCtx) -> Result<PixelBuf, DecodeError> {
        let planes = self.planes(ctx)?;
        let size = self.info.size;
        let mut pixels = PixelBuf::new(self.format(), size, self.info.alpha)?;
        pixels.color = self.info.color.clone();
        pixels.color_assumed = self.info.color_assumed;
        let colors = self.mode.colors();
        let has_alpha = self.info.alpha == Alpha::Straight;
        let used = colors + usize::from(has_alpha);
        let mut rows = zeroed::<u8>(planes.row_bytes * used)?;
        let mut values = zeroed::<[f32; 5]>(size.width as usize)?;
        let stride = pixels.stride as usize;
        let lines = pixels.bytes_mut().chunks_exact_mut(stride);
        for (y, out) in lines.enumerate() {
            if y % 64 == 0 {
                ctx.check()?;
            }
            for (channel, row) in rows.chunks_exact_mut(planes.row_bytes).enumerate() {
                planes.read(channel * size.height as usize + y, row)?;
            }
            let plane = |channel: usize| &rows[channel * planes.row_bytes..][..planes.row_bytes];
            // The usual case needs no floats.
            if self.bits == 8 && self.mode == Mode::Rgb && !has_alpha {
                let colors = plane(0).iter().zip(plane(1)).zip(plane(2));
                for (out, ((r, g), b)) in out.as_chunks_mut().0.iter_mut().zip(colors) {
                    *out = [*r, *g, *b, 255];
                }
                continue;
            }
            for channel in 0..used {
                let slot = if channel == colors { 4 } else { channel };
                self.read_values(plane(channel), slot, &mut values);
            }
            if let Some(ink) = &self.ink {
                print(ink, &mut values);
            }
            for (x, value) in values.iter_mut().enumerate() {
                if !has_alpha {
                    value[4] = 1.0;
                }
                self.write(self.rgba(value), x, out);
            }
        }
        Ok(pixels)
    }

    /// Values from 0 to 1, or as they are for floats and palettes.
    fn read_values(&self, row: &[u8], slot: usize, values: &mut [[f32; 5]]) {
        match self.bits {
            1 => {
                for (x, value) in values.iter_mut().enumerate() {
                    let is_black = row[x / 8] >> (7 - x % 8) & 1 == 1;
                    value[slot] = if is_black { 0.0 } else { 1.0 };
                }
            }
            8 => {
                for (value, byte) in values.iter_mut().zip(row) {
                    value[slot] = f32::from(*byte) / 255.0;
                }
            }
            16 => {
                for (value, bytes) in values.iter_mut().zip(row.as_chunks().0) {
                    value[slot] = f32::from(u16::from_be_bytes(*bytes)) / 65535.0;
                }
            }
            _ => {
                for (value, bytes) in values.iter_mut().zip(row.as_chunks().0) {
                    value[slot] = f32::from_be_bytes(*bytes);
                }
            }
        }
    }

    fn rgba(&self, [a, b, c, d, alpha]: &[f32; 5]) -> [f32; 4] {
        let mut color = match self.mode {
            Mode::Bitmap | Mode::Gray => [*a; 3],
            Mode::Rgb => [*a, *b, *c],
            // The profile has made red, green and blue of them.
            Mode::Cmyk if self.ink.is_some() => [*a, *b, *c],
            Mode::Cmyk => [a * d, b * d, c * d],
            Mode::Lab => lab_to_srgb(*a, *b, *c),
            Mode::Indexed => {
                let index = (a * 255.0).round() as usize;
                [0, 256, 512].map(|plane| {
                    let value = self.palette.get(plane + index).copied();
                    f32::from(value.unwrap_or(0)) / 255.0
                })
            }
        };
        // Photoshop puts the transparent parts on white.
        if *alpha > 0.0 && *alpha < 1.0 {
            color = color.map(|v| ((v - 1.0 + alpha) / alpha).max(0.0));
        }
        [color[0], color[1], color[2], *alpha]
    }

    fn write(&self, color: [f32; 4], x: usize, out: &mut [u8]) {
        let color = color.into_iter();
        match self.bits {
            16 | 32 => {
                let out = &mut out.as_chunks_mut::<2>().0[x * 4..][..4];
                for (out, value) in out.iter_mut().zip(color) {
                    let word = if self.bits == 16 {
                        (value * 65535.0).round() as u16
                    } else {
                        to_half(value)
                    };
                    *out = word.to_ne_bytes();
                }
            }
            _ => {
                for (out, value) in out[x * 4..][..4].iter_mut().zip(color) {
                    *out = (value * 255.0).round() as u8;
                }
            }
        }
    }
}

/// Gives the pixels the colours that the inks have on paper.
fn print(ink: &Ink, values: &mut [[f32; 5]]) {
    let mut inks = [[0.0; 4]; 64];
    for values in values.chunks_mut(64) {
        let inks = &mut inks[..values.len()];
        for (ink, [c, m, y, k, _]) in inks.iter_mut().zip(&*values) {
            *ink = [1.0 - c, 1.0 - m, 1.0 - y, 1.0 - k];
        }
        ink.convert(inks);
        for (value, color) in values.iter_mut().zip(&*inks) {
            value[..4].copy_from_slice(color);
        }
    }
}

/// `l`, `a` and `b` from 0 to 1, where 0.5 is no colour. The white is that of paper, D50.
fn lab_to_srgb(l: f32, a: f32, b: f32) -> [f32; 3] {
    let y = (l * 100.0 + 16.0) / 116.0;
    let x = y + (a * 255.0 - 128.0) / 500.0;
    let z = y - (b * 255.0 - 128.0) / 200.0;
    let linear = |v: f32| {
        if v > 6.0 / 29.0 {
            v * v * v
        } else {
            (v - 16.0 / 116.0) / 7.787
        }
    };
    let [x, y, z] = [linear(x) * 0.9642, linear(y), linear(z) * 0.8249];
    [
        3.133856 * x - 1.6168667 * y - 0.4906146 * z,
        -0.9787684 * x + 1.9161415 * y + 0.033454 * z,
        0.0719453 * x - 0.2289914 * y + 1.4052427 * z,
    ]
    .map(|v| {
        let v = v.clamp(0.0, 1.0);
        if v <= 0.0031308 {
            v * 12.92
        } else {
            1.055 * v.powf(1.0 / 2.4) - 0.055
        }
    })
}

impl ImageReader for PsdReader {
    fn info(&self) -> &ImageInfo {
        &self.info
    }

    fn preview(&mut self, _: u32, ctx: &DecodeCtx) -> Result<Option<Decoded>, DecodeError> {
        let Some(bytes) = self.thumbnail.clone() else {
            return Ok(None);
        };
        let small = ZuneJpeg
            .open(Arc::new(MemorySource::new(bytes)), ctx)
            .and_then(|mut reader| reader.decode(&DecodeReq::FULL, ctx));
        match small {
            Ok(small) => Ok(Some(Decoded {
                full_size: self.info.full_size(),
                quality: Quality::Preview,
                ..small
            })),
            Err(e @ (DecodeError::Cancelled | DecodeError::TimedOut)) => Err(e),
            // The picture itself may still be fine.
            Err(_) => Ok(None),
        }
    }

    fn decode(&mut self, req: &DecodeReq, ctx: &DecodeCtx) -> Result<Decoded, DecodeError> {
        ctx.check()?;
        if let Target::Region { .. } = req.target {
            return Err(no_regions(FORMAT));
        }
        if !self.is_finished {
            // The layers are not put together here, so the small picture is all there is.
            let quality = match req.target {
                Target::Full => Quality::Full,
                _ => Quality::Fit,
            };
            return match self.preview(0, ctx)? {
                Some(small) => Ok(Decoded { quality, ..small }),
                None => Err(DecodeError::unsupported(
                    FORMAT,
                    "saved in Photoshop without \"Maximize compatibility\"",
                )),
            };
        }
        ctx.limits
            .check_output(self.format().bytes(self.info.size))?;
        decode_whole(self.whole(ctx)?, &self.info, req.target, ctx)
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;
    use crate::rows::tests::decode;

    /// A file with one row, no layers and these resources.
    fn file(
        mode: u16,
        bits: u16,
        size: [u32; 2],
        resources: &[(u16, &[u8])],
        data: &[u8],
    ) -> Vec<u8> {
        let channels: u16 = if mode == 4 { 4 } else { 3 };
        let mut file = b"8BPS\0\x01\0\0\0\0\0\0".to_vec();
        file.extend(channels.to_be_bytes());
        file.extend([size[1], size[0]].map(u32::to_be_bytes).as_flattened());
        file.extend([bits, mode].map(u16::to_be_bytes).as_flattened());
        file.extend([0; 4]);
        let mut blocks = Vec::new();
        for (id, data) in resources {
            blocks.extend(b"8BIM");
            blocks.extend(id.to_be_bytes());
            blocks.extend([0, 0]);
            blocks.extend((data.len() as u32).to_be_bytes());
            blocks.extend(*data);
            blocks.resize(blocks.len().next_multiple_of(2), 0);
        }
        file.extend((blocks.len() as u32).to_be_bytes());
        file.extend(blocks);
        file.extend([0; 4]);
        file.extend(data);
        file
    }

    fn packed(compression: u8, data: &[u8]) -> Vec<u8> {
        let fast = flate2::Compression::fast();
        let mut packer = flate2::write::ZlibEncoder::new(vec![0, compression], fast);
        packer.write_all(data).unwrap();
        packer.finish().unwrap()
    }

    fn pixels(file: Vec<u8>) -> Vec<u8> {
        let shown = decode(&Psd, file, Target::Full).unwrap();
        shown.base.bytes().to_vec()
    }

    #[test]
    fn packed_pictures() {
        let expected = [1, 5, 7, 255, 3, 4, 7, 255];
        let plain = packed(2, &[1, 3, 5, 4, 7, 7]);
        assert_eq!(pixels(file(3, 8, [2, 1], &[], &plain)), expected);
        let differences = packed(3, &[1, 2, 5, 255, 7, 0]);
        assert_eq!(pixels(file(3, 8, [2, 1], &[], &differences)), expected);

        let mut deep = [0x01, 0x02, 0x00, 0xff, 0, 0, 0, 0];
        undo_differences(&mut deep, 16);
        assert_eq!(deep, [0x01, 0x02, 0x02, 0x01, 0x02, 0x01, 0x02, 0x01]);
        // 1.0 and 2.0 are 3f800000 and 40000000.
        let mut floats = [0x3f, 0x01, 0x40, 0x80, 0, 0, 0, 0];
        undo_differences(&mut floats, 32);
        assert_eq!(floats, [0x3f, 0x80, 0, 0, 0x40, 0, 0, 0]);
    }

    #[test]
    fn a_file_with_layers_only_shows_its_thumbnail() {
        let version = [0, 0, 0, 1, 0];
        let blank = [&[0, 0][..], &[255; 6]].concat();
        let nothing = file(3, 8, [2, 1], &[(1057, &version)], &blank);
        let refused = decode(&Psd, nothing, Target::Full);
        assert!(matches!(refused, Err(DecodeError::Unsupported { .. })));

        let jpeg = [&[0; 28][..], &fm_testkit::corpus_bytes("a.jpg")].concat();
        let resources: [(u16, &[u8]); 2] = [(1036, &jpeg), (1057, &version)];
        let small = decode(&Psd, file(3, 8, [2, 1], &resources, &blank), Target::Full).unwrap();
        assert_eq!(small.full_size, Size::new(2, 1));
        assert!(small.base.width > 2);
    }

    #[test]
    fn a_print_profile_gives_the_colours() {
        let profile = crate::profile::tests::cmyk_profile();
        // Paper, then full cyan. 0 is full ink.
        let data = [0, 0, 255, 0, 255, 255, 255, 255, 255, 255];
        let shown = decode(
            &Psd,
            file(4, 8, [2, 1], &[(1039, &profile)], &data),
            Target::Full,
        );
        let shown = shown.unwrap().base;
        assert_eq!(shown.color, ColorInfo::DisplayP3);
        let [white, cyan] = [&shown.bytes()[..4], &shown.bytes()[4..]];
        assert!(white.iter().all(|v| *v > 245), "{white:?}");
        assert!(cyan[2] > cyan[0] + 50, "{cyan:?}");
    }
}
