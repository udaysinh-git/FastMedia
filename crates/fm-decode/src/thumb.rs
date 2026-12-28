//! Thumbnails: small upright pictures in sRGB with 8 bits and straight alpha.

use fm_color::roll_off;
use fm_core::tune;
use std::sync::Arc;

use bytes::Bytes;
use fm_core::trace::{self, Stage};
use fm_core::{
    Alpha, Cancel, ColorInfo, DecodeCtx, DecodeError, DecodeReq, Decoded, ImageReader,
    MemorySource, Orientation, PixelBuf, PixelFormat, ReadyFrame, Size, Target, TextureAlpha,
    UploadError, UploadFormat, UploadLease,
};

use crate::linear::{Linear, Pixel, zeroed};
use crate::{Prepared, open, resize};

/// Linear Rec.2020 to linear sRGB, column by column.
const TO_SRGB: [[f32; 3]; 3] = [
    [1.660491, -0.1245505, -0.0181508],
    [-0.5876411, 1.1328999, -0.1005789],
    [-0.0728499, -0.0083494, 1.1187297],
];

/// `pixels` have the format `Rgba8` and need no turn.
#[derive(Clone, Debug)]
pub struct Thumb {
    pub pixels: Arc<PixelBuf>,
    /// Displayed size of the picture itself.
    pub full_size: Size,
}

/// A thumbnail from the smaller version that the file holds. `None` when it has none with a long
/// edge of at least `least`, or when the picture is so small that decoding it costs nothing.
/// The result is not larger than `most`.
pub fn embedded_thumb(
    reader: &mut dyn ImageReader,
    least: u32,
    most: u32,
    ctx: &DecodeCtx,
) -> Result<Option<Thumb>, DecodeError> {
    if tune::EXACT_THUMBS.is_on() || reader.info().size.long_edge() <= 2 * least {
        return Ok(None);
    }
    let _span = trace::span(Stage::Preview);
    match reader.preview(least, ctx) {
        Ok(Some(preview)) if preview.base.size().long_edge() >= least => {
            finish(preview, most, ctx).map(Some)
        }
        Err(e @ (DecodeError::Cancelled | DecodeError::TimedOut)) => Err(e),
        // The picture itself may still be fine.
        _ => Ok(None),
    }
}

/// A thumbnail from the picture, with a long edge of `edge` or less for a small picture. A file
/// that is cut off gives what can be read.
pub fn decode_thumb(
    reader: &mut dyn ImageReader,
    edge: u32,
    ctx: &DecodeCtx,
) -> Result<Thumb, DecodeError> {
    let _span = trace::span(Stage::Decode);
    let request = DecodeReq::fit(fitted(reader.info().full_size(), 2 * edge));
    let picture = match reader.decode(&request, ctx) {
        Err(DecodeError::Damaged {
            partial: Some(partial),
            ..
        }) => *partial,
        result => result?,
    };
    finish(picture, edge, ctx)
}

/// Does the part of [`decode_thumb`] that belongs in the process of the decoder, so that few pixels
/// have to leave it: the picture that `request` asks for, already as small as the thumbnail.
pub fn decode_small(
    reader: &mut dyn ImageReader,
    request: &DecodeReq,
    ctx: &DecodeCtx,
) -> Result<Decoded, DecodeError> {
    let full = reader.info().full_size().long_edge();
    let mut picture = reader.decode(request, ctx)?;
    if ctx.limits.thumbnail
        && let Target::Fit { width, height } = request.target
        && width.max(height) < full
    {
        picture.base = shrink_thumb(&picture.base, width.max(height) / 2, ctx)?;
        (picture.gain_map, picture.second_eye) = (None, None);
    }
    Ok(picture)
}

/// Reduces the pixels of a thumbnail until the long edge is `edge`. Never enlarges.
pub fn shrink_thumb(
    pixels: &Arc<PixelBuf>,
    edge: u32,
    ctx: &DecodeCtx,
) -> Result<Arc<PixelBuf>, DecodeError> {
    if pixels.size().long_edge() <= edge {
        return Ok(Arc::clone(pixels));
    }
    let _span = trace::span(Stage::Resize);
    resize(pixels, fitted(pixels.size(), edge), ctx).map(Arc::new)
}

fn finish(picture: Decoded, edge: u32, ctx: &DecodeCtx) -> Result<Thumb, DecodeError> {
    let Decoded {
        base,
        orientation,
        full_size,
        ..
    } = picture;
    let small = shrink_thumb(&base, edge, ctx)?;
    drop(base);
    let _span = trace::span(Stage::Color);
    let is_done = small.format == PixelFormat::Rgba8
        && small.color == ColorInfo::Srgb
        && u64::from(small.stride) == small.format.row_bytes(small.width);
    let pixels = match Arc::try_unwrap(small) {
        Ok(mut pixels) if is_done => {
            pixels.color_assumed = false;
            pixels
        }
        Ok(pixels) => to_srgb(&pixels, ctx)?,
        Err(shared) => to_srgb(&shared, ctx)?,
    };
    Ok(Thumb {
        pixels: Arc::new(turned(pixels, orientation)?),
        full_size,
    })
}

pub(crate) fn fitted(size: Size, edge: u32) -> Size {
    let long = size.long_edge();
    if long <= edge {
        return size;
    }
    let side = |side: u32| {
        let scaled = u64::from(side) * u64::from(edge) + u64::from(long) / 2;
        (scaled / u64::from(long)).max(1) as u32
    };
    Size::new(side(size.width), side(size.height))
}

/// Applies the profile. Colours outside of sRGB are cut off.
pub fn to_srgb(pixels: &PixelBuf, ctx: &DecodeCtx) -> Result<PixelBuf, DecodeError> {
    let prepared = Prepared::new(pixels)?;
    let mut rows = Rows::default();
    prepared.write(pixels, &mut rows, ctx.cancel)?;
    let form = (prepared.format, prepared.to_working);
    rows_to_srgb(&rows.0, pixels.size(), form, pixels.alpha)
}

/// The same for one picture of an animation.
pub fn frame_to_srgb(frame: &ReadyFrame) -> Result<PixelBuf, DecodeError> {
    let alpha = match frame.alpha {
        TextureAlpha::Opaque => Alpha::Opaque,
        TextureAlpha::Premultiplied => Alpha::Straight,
    };
    let form = (frame.format, frame.to_working);
    rows_to_srgb(&frame.rows, frame.size, form, alpha)
}

fn rows_to_srgb(
    rows: &[u8],
    size: Size,
    (format, to_working): (UploadFormat, [[f32; 3]; 3]),
    alpha: Alpha,
) -> Result<PixelBuf, DecodeError> {
    let from = match format {
        UploadFormat::Rgba8Srgb => PixelFormat::Rgba8,
        _ => PixelFormat::Rgba16F,
    };
    let mut out = PixelBuf::new(PixelFormat::Rgba8, size, alpha)?;
    out.color_assumed = false;
    // The rows are premultiplied, so the first step must not do it again.
    let decode = Linear::new(from, Alpha::Opaque, &ColorInfo::Srgb);
    let encode = Linear::new(PixelFormat::Rgba8, alpha, &ColorInfo::Srgb);
    let (Some(decode), Some(encode)) = (decode, encode) else {
        return Err(DecodeError::damaged("no way to sRGB"));
    };
    let matrix = product(TO_SRGB, to_working);
    let is_hdr = format == UploadFormat::Rgba16FloatHdr;
    let mut line = zeroed::<Pixel>(size.width as usize)?;
    let row_bytes = from.row_bytes(size.width) as usize;
    let stride = out.stride as usize;
    let lines = rows.chunks_exact(row_bytes);
    for (from_row, out) in lines.zip(out.bytes_mut().chunks_exact_mut(stride)) {
        decode.decode(from_row, &mut line);
        let texel = row_bytes / line.len();
        for (pixel, bytes) in line.iter_mut().zip(from_row.chunks_exact(texel)) {
            let [mut r, mut g, mut b, _] = pixel.0;
            let alpha = match bytes {
                [_, _, _, alpha] => f32::from(*alpha) / 255.0,
                [.., low, high] => half_alpha(u16::from_ne_bytes([*low, *high])),
                _ => 1.0,
            };
            // Such pictures use the working primaries.
            if is_hdr {
                [r, g, b] = roll_off([r, g, b]);
            }
            let color = |i: usize| matrix[0][i] * r + matrix[1][i] * g + matrix[2][i] * b;
            *pixel = Pixel::new([color(0), color(1), color(2), alpha]);
        }
        encode.encode(&line, out);
    }
    Ok(out)
}

/// A half float from 0 to 1. Smaller steps than 2^-14 do not matter for 8 bits.
fn half_alpha(bits: u16) -> f32 {
    if bits < 0x400 {
        0.0
    } else {
        f32::from_bits((u32::from(bits & 0x7fff) << 13) + (112 << 23))
    }
}

/// `a` after `b`.
fn product(a: [[f32; 3]; 3], b: [[f32; 3]; 3]) -> [[f32; 3]; 3] {
    b.map(|column| std::array::from_fn(|row| (0..3).map(|i| a[i][row] * column[i]).sum()))
}

/// Collects what would go to a texture.
#[derive(Default)]
pub(crate) struct Rows(pub Vec<u8>);

impl UploadLease for Rows {
    fn write(&mut self, _: u32, rows: &[u8], _: &Cancel) -> Result<(), UploadError> {
        self.0.extend_from_slice(rows);
        Ok(())
    }

    fn finish(self: Box<Self>) -> Result<(), UploadError> {
        Ok(())
    }
}

/// The same pixels upright. Only for RGBA with 8 or 16 bits.
pub fn turned(pixels: PixelBuf, orientation: Orientation) -> Result<PixelBuf, DecodeError> {
    if orientation == Orientation::Normal {
        return Ok(pixels);
    }
    let stored = pixels.size();
    let size = orientation.apply(stored);
    let mut out = PixelBuf::new(pixels.format, size, pixels.alpha)?;
    out.color_assumed = pixels.color_assumed;
    let bytes = out.bytes_mut();
    if pixels.format.block_bytes() == 8 {
        turn::<8>(pixels.bytes(), bytes, stored, orientation);
    } else {
        turn::<4>(pixels.bytes(), bytes, stored, orientation);
    }
    Ok(out)
}

fn turn<const TEXEL: usize>(from: &[u8], to: &mut [u8], stored: Size, orientation: Orientation) {
    let size = orientation.apply(stored);
    let (right, bottom) = (stored.width - 1, stored.height - 1);
    let (from, _) = from.as_chunks::<TEXEL>();
    let (to, _) = to.as_chunks_mut::<TEXEL>();
    for (y, row) in (0..).zip(to.chunks_exact_mut(size.width as usize)) {
        for (x, to) in (0..).zip(row) {
            let (x, y) = match orientation {
                Orientation::Normal => (x, y),
                Orientation::FlipH => (right - x, y),
                Orientation::Rotate180 => (right - x, bottom - y),
                Orientation::FlipV => (x, bottom - y),
                Orientation::Transpose => (y, x),
                Orientation::Rotate90 => (y, bottom - x),
                Orientation::Transverse => (right - y, bottom - x),
                Orientation::Rotate270 => (right - y, x),
            };
            *to = from[y as usize * stored.width as usize + x as usize];
        }
    }
}

/// The bytes for the store: a QOI file, which [`unpack_thumb`] and every viewer can read.
pub fn pack_thumb(pixels: &PixelBuf) -> Vec<u8> {
    let has_alpha = pixels.alpha == Alpha::Straight;
    let mut out = Vec::with_capacity(pixels.bytes().len() / 2);
    out.extend_from_slice(b"qoif");
    out.extend_from_slice(&pixels.width.to_be_bytes());
    out.extend_from_slice(&pixels.height.to_be_bytes());
    out.extend_from_slice(&[if has_alpha { 4 } else { 3 }, 0]);
    let mut seen = [[0_u8; 4]; 64];
    let mut last = [0, 0, 0, 255];
    let mut run = 0_u8;
    for y in 0..pixels.height {
        for &[r, g, b, a] in pixels.row(y).as_chunks::<4>().0 {
            let pixel = [r, g, b, if has_alpha { a } else { 255 }];
            if pixel == last {
                run += 1;
                if run == 62 {
                    out.push(0xc0 | (run - 1));
                    run = 0;
                }
                continue;
            }
            if run > 0 {
                out.push(0xc0 | (run - 1));
                run = 0;
            }
            let [r, g, b, a] = pixel;
            let sum = [(r, 3), (g, 5), (b, 7), (a, 11)]
                .iter()
                .map(|&(value, factor)| usize::from(value) * factor)
                .sum::<usize>();
            let place = sum % 64;
            if seen[place] == pixel {
                out.push(place as u8);
            } else {
                seen[place] = pixel;
                let [red, green, blue] = [(r, last[0]), (g, last[1]), (b, last[2])]
                    .map(|(new, old)| new.wrapping_sub(old));
                let small = [red, green, blue].map(|change| change.wrapping_add(2));
                let (wide, by_red, by_blue) = (
                    green.wrapping_add(32),
                    red.wrapping_sub(green).wrapping_add(8),
                    blue.wrapping_sub(green).wrapping_add(8),
                );
                if a != last[3] {
                    out.extend_from_slice(&[0xff, r, g, b, a]);
                } else if small.iter().all(|change| *change < 4) {
                    out.push(0x40 | small[0] << 4 | small[1] << 2 | small[2]);
                } else if wide < 64 && by_red < 16 && by_blue < 16 {
                    out.extend_from_slice(&[0x80 | wide, by_red << 4 | by_blue]);
                } else {
                    out.extend_from_slice(&[0xfe, r, g, b]);
                }
            }
            last = pixel;
        }
    }
    if run > 0 {
        out.push(0xc0 | (run - 1));
    }
    out.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 1]);
    out
}

pub fn unpack_thumb(file: impl Into<Bytes>, ctx: &DecodeCtx) -> Result<Arc<PixelBuf>, DecodeError> {
    let source: Arc<dyn fm_core::ByteSource> = Arc::new(MemorySource::new(file));
    let mut opened = open(&source, None, ctx)?;
    let picture = opened.reader.decode(&DecodeReq::FULL, ctx)?;
    Ok(picture.base)
}

#[cfg(test)]
mod tests {
    use fm_core::Limits;
    use fm_testkit::corpus;

    use super::*;

    fn with_reader<T>(name: &str, run: impl FnOnce(&mut dyn ImageReader, &DecodeCtx) -> T) -> T {
        let (cancel, limits) = (Cancel::new(), Limits::for_open());
        let ctx = DecodeCtx::new(&cancel, &limits);
        let source: Arc<dyn fm_core::ByteSource> = corpus(name);
        run(&mut *open(&source, Some(name), &ctx).unwrap().reader, &ctx)
    }

    #[test]
    fn thumbnails_are_upright_and_survive_the_store() {
        // The profile, the turn and the alpha channel.
        for (name, size) in [
            ("b.jpg", Size::new(96, 128)),
            ("adobe-rgb.jpg", Size::default()),
            ("c.png", Size::new(128, 80)),
        ] {
            with_reader(name, |reader, ctx| {
                let thumb = decode_thumb(reader, 128, ctx).unwrap();
                assert_eq!(thumb.full_size, reader.info().full_size(), "{name}");
                if !size.is_empty() {
                    assert_eq!(thumb.pixels.size(), size, "{name}");
                }
                let back = unpack_thumb(pack_thumb(&thumb.pixels), ctx).unwrap();
                assert_eq!(back.alpha, thumb.pixels.alpha);
                assert_eq!(back.bytes(), thumb.pixels.bytes(), "{name}");
            });
        }
    }

    #[test]
    fn a_stored_preview_is_used_when_it_is_large_enough() {
        with_reader("b.jpg", |reader, ctx| {
            let small = embedded_thumb(reader, 128, 320, ctx).unwrap().unwrap();
            assert_eq!(small.pixels.size(), Size::new(120, 160));
            assert_eq!(small.full_size, Size::new(480, 640));
            assert!(embedded_thumb(reader, 256, 320, ctx).unwrap().is_none());
        });
    }
}
