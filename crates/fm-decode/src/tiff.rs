//! TIFF through `heifer-tiff`, which knows strips, tiles and all usual compressions.

use std::io::Cursor;
use std::sync::Arc;

use bytes::Bytes;
use fm_core::{
    Alpha, ByteSource, ColorInfo, DecodeCtx, DecodeError, DecodeReq, Decoded, Decoder, DecoderCaps,
    DecoderId, FormatId, ImageInfo, ImageReader, Orientation, PixelBuf, PixelFormat, Size, Target,
};
use heifer_tiff::{Error, Options, Photometric, SampleData};

use crate::buffer::{fill, rgba8, rgba16};
use crate::input;
use crate::linear::{to_half, zeroed};
use crate::profile::{is_gray, is_rgb};
use crate::rows::{cut_off, decode_whole, no_regions, spoiled, still};

const FORMAT: FormatId = FormatId::Tiff;
/// Several pictures are decoded at the same time, so one does not take all cores.
const THREADS: usize = 4;

pub struct Tiff;

impl Decoder for Tiff {
    fn id(&self) -> DecoderId {
        DecoderId("heifer.tiff")
    }

    /// RAW files without a JPEG sometimes have finished pixels.
    fn formats(&self) -> &'static [FormatId] {
        &[
            FORMAT,
            FormatId::Dng,
            FormatId::Nef,
            FormatId::Arw,
            FormatId::Pef,
            FormatId::Srw,
        ]
    }

    fn caps(&self) -> DecoderCaps {
        DecoderCaps::PAGES
    }

    fn open(
        &self,
        src: Arc<dyn ByteSource>,
        ctx: &DecodeCtx,
    ) -> Result<Box<dyn ImageReader>, DecodeError> {
        let bytes = input::read_whole(&*src, ctx)?;
        Ok(Box::new(TiffReader::at_page(bytes, 0, ctx)?))
    }
}

struct TiffReader {
    bytes: Bytes,
    page: usize,
    info: ImageInfo,
    is_float: bool,
}

impl TiffReader {
    fn at_page(bytes: Bytes, page: usize, ctx: &DecodeCtx) -> Result<Self, DecodeError> {
        ctx.check()?;
        let failed = |e| map_error(e, ctx);
        let header = if page == 0 {
            heifer_tiff::read_info_with_options(&bytes, &options(ctx)).map_err(failed)?
        } else {
            open_page(&bytes, page, ctx)?.info().clone()
        };
        let size = Size::new(header.width, header.height);
        if size.is_empty() {
            return Err(DecodeError::damaged("the picture has no pixels"));
        }
        ctx.limits.check_side(size)?;
        let metadata = heifer_tiff::read_page_metadata(&bytes, page).unwrap_or_default();
        let orientation = match header.orientation {
            heifer_tiff::Orientation::TopRight => 2,
            heifer_tiff::Orientation::BottomRight => 3,
            heifer_tiff::Orientation::BottomLeft => 4,
            heifer_tiff::Orientation::LeftTop => 5,
            heifer_tiff::Orientation::RightTop => 6,
            heifer_tiff::Orientation::RightBottom => 7,
            heifer_tiff::Orientation::LeftBottom => 8,
            _ => 1,
        };
        // The pixels arrive as RGB, so a profile for ink is wrong for them.
        let profile = metadata.icc.filter(|profile| match header.photometric {
            Photometric::Rgb | Photometric::Palette | Photometric::YCbCr => is_rgb(profile),
            Photometric::WhiteIsZero | Photometric::BlackIsZero => is_gray(profile),
            _ => false,
        });
        let color = match profile {
            Some(profile) => Some(ColorInfo::icc(profile)),
            // Programs that write floats mean linear light.
            None if header.is_float => Some(ColorInfo::Cicp {
                primaries: 1,
                transfer: 8,
                matrix: 0,
                full_range: true,
            }),
            None => None,
        };
        let alpha = if header.has_alpha {
            Alpha::Straight
        } else {
            Alpha::Opaque
        };
        let info = ImageInfo {
            orientation: Orientation::from_exif(orientation),
            bits_per_channel: header.bit_depth,
            color_assumed: color.is_none(),
            color: color.unwrap_or(ColorInfo::Srgb),
            pages: u32::try_from(header.page_count).unwrap_or(1).max(1),
            ..still(FORMAT, size, alpha)
        };
        Ok(Self {
            bytes,
            page,
            info,
            is_float: header.is_float,
        })
    }
}

fn open_page<'a>(
    bytes: &'a [u8],
    page: usize,
    ctx: &DecodeCtx,
) -> Result<heifer_tiff::Decoder<Cursor<&'a [u8]>>, DecodeError> {
    let failed = |e| map_error(e, ctx);
    let file = heifer_tiff::Decoder::with_options(Cursor::new(bytes), &options(ctx));
    let mut file = file.map_err(failed)?;
    file.set_page(page).map_err(failed)?;
    Ok(file)
}

fn options(ctx: &DecodeCtx) -> Options {
    Options {
        max_alloc: ctx.limits.max_output_bytes,
        max_threads: THREADS,
        ..Options::new()
    }
}

impl TiffReader {
    fn whole(&self, ctx: &DecodeCtx) -> Result<PixelBuf, DecodeError> {
        let (options, size) = (options(ctx), self.info.size);
        let failed = |e| map_error(e, ctx);
        if self.is_float {
            return self.floats(ctx);
        }
        if self.info.bits_per_channel <= 8 {
            let image =
                heifer_tiff::decode_page_with_options::<u8>(&self.bytes, self.page, &options);
            return rgba8(&self.info, size, &image.map_err(failed)?.data);
        }
        let image = heifer_tiff::decode_page_with_options::<u16>(&self.bytes, self.page, &options);
        let mut image = image.map_err(failed)?;
        rgba16(&self.info, size, &mut image.data, image.bit_depth)
    }

    /// Values above white stay for the display.
    fn floats(&self, ctx: &DecodeCtx) -> Result<PixelBuf, DecodeError> {
        let samples = if self.page == 0 {
            heifer_tiff::decode_samples_with_options(&self.bytes, &options(ctx))
        } else {
            let whole = heifer_tiff::Region {
                x: 0,
                y: 0,
                width: self.info.size.width,
                height: self.info.size.height,
            };
            open_page(&self.bytes, self.page, ctx)?.decode_samples(whole)
        };
        let samples = samples.map_err(|e| map_error(e, ctx))?;
        let values = match samples.data {
            SampleData::F32(values) => values,
            SampleData::F64(values) => values.into_iter().map(|v| v as f32).collect(),
            _ => return Err(DecodeError::unsupported(FORMAT, "samples of this type")),
        };
        let channels = usize::from(samples.channels.max(1));
        let is_gray = samples.colours < 3;
        let alpha = samples.alpha.map(usize::from);
        let mut rows = zeroed::<[u8; 2]>(values.len() / channels * 4)?;
        let pixels = values.chunks_exact(channels);
        for (out, pixel) in rows.as_chunks_mut::<4>().0.iter_mut().zip(pixels) {
            let color = |i: usize| pixel.get(if is_gray { 0 } else { i }).copied();
            let alpha = alpha.and_then(|i| pixel.get(i)).copied();
            let all = [color(0), color(1), color(2), Some(alpha.unwrap_or(1.0))];
            *out = all.map(|value| to_half(value.unwrap_or(0.0)).to_ne_bytes());
        }
        let bytes = rows.as_flattened();
        fill(&self.info, self.info.size, PixelFormat::Rgba16F, bytes)
    }
}

impl ImageReader for TiffReader {
    fn info(&self) -> &ImageInfo {
        &self.info
    }

    fn turn_to(&mut self, page: u32, ctx: &DecodeCtx) -> Result<(), DecodeError> {
        if page >= self.info.pages {
            return Err(DecodeError::damaged("the file has no such page"));
        }
        if page as usize != self.page {
            *self = Self::at_page(self.bytes.clone(), page as usize, ctx)?;
        }
        Ok(())
    }

    fn preview(&mut self, _: u32, _: &DecodeCtx) -> Result<Option<Decoded>, DecodeError> {
        Ok(None)
    }

    fn decode(&mut self, req: &DecodeReq, ctx: &DecodeCtx) -> Result<Decoded, DecodeError> {
        ctx.check()?;
        if let Target::Region { .. } = req.target {
            return Err(no_regions(FORMAT));
        }
        self.turn_to(req.page, ctx)?;
        // The crate holds its result while it is copied.
        let format = match self.info.bits_per_channel {
            _ if self.is_float => PixelFormat::Rgba16F,
            0..=8 => PixelFormat::Rgba8,
            _ => PixelFormat::Rgba16,
        };
        let bytes = format.bytes(self.info.size);
        ctx.limits.check_output(bytes.saturating_mul(2))?;
        let pixels = self.whole(ctx)?;
        decode_whole(pixels, &self.info, req.target, ctx)
    }
}

fn map_error(error: Error, ctx: &DecodeCtx) -> DecodeError {
    match error {
        Error::UnexpectedEof => cut_off(),
        Error::Limits => DecodeError::TooLarge {
            needed: ctx.limits.max_output_bytes.saturating_add(1),
            allowed: ctx.limits.max_output_bytes,
        },
        Error::UnsupportedBigTiff
        | Error::UnsupportedCompression(_)
        | Error::UnsupportedPhotometric(_)
        | Error::UnsupportedBitsPerSample(_)
        | Error::UnsupportedSamplesPerPixel(_)
        | Error::UnsupportedPlanarConfiguration(_)
        | Error::UnsupportedFillOrder(_)
        | Error::UnsupportedPredictor(_)
        | Error::UnsupportedSampleFormat(_)
        | Error::UnsupportedSubSampling(..) => DecodeError::unsupported(FORMAT, error.to_string()),
        other => spoiled(other),
    }
}

#[cfg(test)]
mod tests {
    use fm_core::{Cancel, Limits, MemorySource};

    use super::*;

    #[test]
    fn every_page_can_be_shown() {
        let page = |side: u32| {
            let data = vec![side as u8; (side * side * 4) as usize];
            heifer_tiff::Image::new(side, side, 8, true, data)
        };
        let pages = [page(3), page(5)];
        let file = heifer_tiff::encode_pages(&pages, &heifer_tiff::EncodeOptions::default());
        let (cancel, limits) = (Cancel::new(), Limits::for_open());
        let ctx = DecodeCtx::new(&cancel, &limits);
        let source = Arc::new(MemorySource::new(file.unwrap()));
        let mut reader = Tiff.open(source, &ctx).unwrap();
        assert_eq!(reader.info().pages, 2);
        for (page, side) in [(1, 5), (0, 3)] {
            reader.turn_to(page, &ctx).unwrap();
            assert_eq!(reader.info().full_size(), Size::new(side, side));
            let req = DecodeReq {
                page,
                target: Target::Full,
            };
            let shown = reader.decode(&req, &ctx).unwrap().base;
            assert_eq!(
                (shown.size(), shown.bytes()[0]),
                (Size::new(side, side), side as u8)
            );
        }
        assert!(reader.turn_to(2, &ctx).is_err());
    }
}
