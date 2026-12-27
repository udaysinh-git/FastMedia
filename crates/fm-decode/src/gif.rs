use std::io::Cursor;
use std::num::NonZeroU64;
use std::sync::Arc;

use ::gif::{ColorOutput, DecodeOptions, DecodingError, MemoryLimit};
use bytes::Bytes;
use fm_core::{
    Alpha, ByteSource, ColorInfo, DecodeCtx, DecodeError, DecodeReq, Decoded, Decoder, DecoderCaps,
    DecoderId, FormatId, FrameReader, ImageInfo, ImageReader, PixelBuf, PixelFormat, Rect, Size,
    Target,
};

use crate::anim::GifFrames;
use crate::input;
use crate::linear::zeroed;
use crate::rows::{cut_off, decode_whole, no_regions, still};

const FORMAT: FormatId = FormatId::Gif;

pub struct Gif;

impl Decoder for Gif {
    fn id(&self) -> DecoderId {
        DecoderId("gif.gif")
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
        let (_, first) = start(&bytes, ctx)?;
        let mut size = first.screen;
        if size.is_empty() {
            let Rect {
                x,
                y,
                width,
                height,
            } = first.area;
            size = Size::new(x + width, y + height);
        }
        if size.is_empty() {
            return Err(DecodeError::damaged("the picture has no pixels"));
        }
        ctx.limits.check_side(size)?;
        let fills_screen = first.area
            == Rect {
                x: 0,
                y: 0,
                width: size.width,
                height: size.height,
            };
        let alpha = if fills_screen && !first.has_transparency {
            Alpha::Opaque
        } else {
            Alpha::Straight
        };
        let info = ImageInfo {
            color_assumed: first.profile.is_none(),
            color: first.profile.map_or(ColorInfo::Srgb, ColorInfo::icc),
            frames: None,
            ..still(FORMAT, size, alpha)
        };
        Ok(Box::new(GifReader { bytes, info }))
    }
}

struct GifReader {
    bytes: Bytes,
    info: ImageInfo,
}

type Reader = ::gif::Decoder<Cursor<Bytes>>;

struct FirstFrame {
    screen: Size,
    area: Rect,
    interlaced: bool,
    has_transparency: bool,
    colors: Box<[[u8; 4]; 256]>,
    profile: Option<Vec<u8>>,
}

/// Reads everything in front of the pixels of the first frame.
fn start(bytes: &Bytes, ctx: &DecodeCtx) -> Result<(Reader, FirstFrame), DecodeError> {
    ctx.check()?;
    // Holds for the metadata, the pixels go into our own memory.
    let metadata = NonZeroU64::MIN.saturating_add(64 << 20);
    let mut options = DecodeOptions::new();
    options.set_color_output(ColorOutput::Indexed);
    options.set_memory_limit(MemoryLimit::Bytes(metadata));
    let mut decoder = options
        .read_info(Cursor::new(bytes.clone()))
        .map_err(map_error)?;
    let screen = Size::new(decoder.width().into(), decoder.height().into());
    let frame = decoder.next_frame_info().map_err(map_error)?;
    let frame = frame.ok_or_else(|| DecodeError::damaged("the file has no frames"))?;
    let area = Rect {
        x: frame.left.into(),
        y: frame.top.into(),
        width: frame.width.into(),
        height: frame.height.into(),
    };
    let (interlaced, transparent) = (frame.interlaced, frame.transparent);

    // Indexes without a colour are black.
    let mut colors = Box::new([[0, 0, 0, 255]; 256]);
    let stored = decoder.palette().map_err(map_error)?;
    for (color, [r, g, b]) in colors.iter_mut().zip(stored.as_chunks().0) {
        *color = [*r, *g, *b, 255];
    }
    if let Some(index) = transparent {
        colors[usize::from(index)][3] = 0;
    }
    let first = FirstFrame {
        screen,
        area,
        interlaced,
        has_transparency: transparent.is_some(),
        colors,
        profile: decoder.icc_profile().map(<[u8]>::to_vec),
    };
    Ok((decoder, first))
}

impl ImageReader for GifReader {
    fn info(&self) -> &ImageInfo {
        &self.info
    }

    fn preview(&mut self, _: u32, _: &DecodeCtx) -> Result<Option<Decoded>, DecodeError> {
        Ok(None)
    }

    fn frames(self: Box<Self>) -> Option<Box<dyn FrameReader>> {
        let frames = GifFrames::new(self.bytes, self.info).ok()?;
        Some(Box::new(frames))
    }

    /// Gives the first frame on a transparent screen.
    fn decode(&mut self, req: &DecodeReq, ctx: &DecodeCtx) -> Result<Decoded, DecodeError> {
        if let Target::Region { .. } = req.target {
            return Err(no_regions(FORMAT));
        }
        let size = self.info.size;
        ctx.limits.check_output(PixelFormat::Rgba8.bytes(size))?;
        let (mut decoder, first) = start(&self.bytes, ctx)?;
        let mut pixels = PixelBuf::new(PixelFormat::Rgba8, size, self.info.alpha)?;
        pixels.color = self.info.color.clone();
        pixels.color_assumed = self.info.color_assumed;

        let area = first.area;
        let mut row = zeroed::<u8>(area.width as usize)?;
        let stride = pixels.stride as usize;
        let mut finished = 0;
        let mut result = Ok(());
        // A frame without width has no rows to read.
        let rows = if area.width == 0 { 0 } else { area.height };
        for y in row_order(rows, first.interlaced) {
            ctx.check()?;
            result = match decoder.fill_buffer(&mut row) {
                Ok(true) => Ok(()),
                Ok(false) => Err(cut_off()),
                Err(e) => Err(map_error(e)),
            };
            if result.is_err() {
                break;
            }
            finished += 1;
            // Parts of the frame may lie outside the screen.
            if area.y + y >= size.height || area.x >= size.width {
                continue;
            }
            let out = &mut pixels.bytes_mut()[(area.y + y) as usize * stride..][..stride];
            let out = &mut out.as_chunks_mut().0[area.x as usize..];
            for (out, index) in out.iter_mut().zip(&row) {
                *out = first.colors[usize::from(*index)];
            }
        }

        match result {
            Err(DecodeError::Damaged { detail, .. }) if finished > 0 => Err(DecodeError::Damaged {
                detail,
                partial: Some(Box::new(decode_whole(pixels, &self.info, req.target, ctx)?)),
            }),
            Err(e) => Err(e),
            Ok(()) => decode_whole(pixels, &self.info, req.target, ctx),
        }
    }
}

/// The rows of a frame in the order in which the file stores them.
pub(crate) fn row_order(height: u32, interlaced: bool) -> impl Iterator<Item = u32> {
    let passes: &[(u32, usize)] = if interlaced {
        &[(0, 8), (4, 8), (2, 4), (1, 2)]
    } else {
        &[(0, 1)]
    };
    passes
        .iter()
        .flat_map(move |(first, step)| (*first..height).step_by(*step))
}

pub(crate) fn map_error(error: DecodingError) -> DecodeError {
    match error {
        DecodingError::Io(e) => e.into(),
        DecodingError::UnexpectedEof => cut_off(),
        other => DecodeError::damaged(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rows::tests::decode;

    /// A frame of 2 x 2 pixels with the indexes 0, 1, 1, 0 at `left` and `top`.
    fn file(screen: [u8; 2], left: u8, top: u8, transparent: Option<u8>) -> Vec<u8> {
        let mut file = b"GIF89a".to_vec();
        file.extend([screen[0], 0, screen[1], 0, 0x80, 0, 0]);
        file.extend([10, 20, 30, 40, 50, 60]);
        if let Some(index) = transparent {
            file.extend([0x21, 0xf9, 4, 1, 0, 0, index, 0]);
        }
        file.extend([0x2c, left, 0, top, 0, 2, 0, 2, 0, 0]);
        // The codes clear, 0, 1 and 1 with 3 bits, then 0 and the end with 4 bits.
        let bits = 4_u32 | 1 << 6 | 1 << 9 | 5 << 16;
        file.extend([2, 3]);
        file.extend(&bits.to_le_bytes()[..3]);
        file.extend([0, 0x3b]);
        file
    }

    const DARK: [u8; 4] = [10, 20, 30, 255];
    const LIGHT: [u8; 4] = [40, 50, 60, 255];
    const NONE: [u8; 4] = [0; 4];

    #[test]
    fn the_frame_is_placed_on_the_screen() {
        let whole = decode(&Gif, file([2, 2], 0, 0, None), Target::Full).unwrap();
        let expected = [DARK, LIGHT, LIGHT, DARK];
        assert_eq!(whole.base.bytes(), expected.as_flattened());

        let moved = decode(&Gif, file([3, 2], 1, 1, None), Target::Full).unwrap();
        assert_eq!(moved.base.alpha, Alpha::Straight);
        let expected = [NONE, NONE, NONE, NONE, DARK, LIGHT];
        assert_eq!(moved.base.bytes(), expected.as_flattened());

        let outside = decode(&Gif, file([1, 1], 5, 5, None), Target::Full).unwrap();
        assert_eq!(outside.base.bytes(), NONE);
        let no_screen = decode(&Gif, file([0, 0], 0, 1, None), Target::Full).unwrap();
        assert_eq!(no_screen.base.size(), Size::new(2, 3));
    }

    #[test]
    fn one_index_can_be_transparent() {
        let found = decode(&Gif, file([2, 2], 0, 0, Some(1)), Target::Full).unwrap();
        let alphas: Vec<u8> = found
            .base
            .bytes()
            .iter()
            .skip(3)
            .step_by(4)
            .copied()
            .collect();
        assert_eq!(alphas, [255, 0, 0, 255]);
    }

    #[test]
    fn interlaced_rows_come_in_four_passes() {
        let order: Vec<u32> = row_order(10, true).collect();
        assert_eq!(order, [0, 8, 4, 2, 6, 1, 3, 5, 7, 9]);
        assert_eq!(row_order(3, false).collect::<Vec<_>>(), [0, 1, 2]);
        assert_eq!(row_order(0, true).count(), 0);
    }
}
