use std::io::{self, BufReader, Cursor, Read, Seek, SeekFrom};
use std::sync::Arc;

use bytes::Bytes;
use fm_core::{
    Alpha, ByteSource, Cancel, ColorInfo, DecodeCtx, DecodeError, DecodeReq, Decoded, Decoder,
    DecoderCaps, DecoderId, FormatId, FrameReader, ImageInfo, ImageReader, Limits, PixelBuf,
    PixelFormat, Size, Target,
};
use image_webp::{DecodingError, WebPDecoder};

use crate::anim::WebPFrames;
use crate::exif::ExifData;
use crate::profile::{self, MAX_PROFILE};
use crate::rows::{cut_off, decode_whole, decoded, no_regions, spoiled, still};
use crate::{coded, input};

const FORMAT: FormatId = FormatId::WebP;

pub struct WebP;

impl Decoder for WebP {
    fn id(&self) -> DecoderId {
        DecoderId("webp.image-webp")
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
        let bytes = without_false_alpha(input::read_whole(&*src, ctx)?);
        let info = read_info(&bytes, ctx)?;
        Ok(Box::new(WebPReader { bytes, info }))
    }
}

/// Some files announce alpha and have none, which the crate takes for damage. Browsers show them as
/// opaque.
fn without_false_alpha(bytes: Bytes) -> Bytes {
    const FLAGS: usize = 20;
    const ALPHA: u8 = 0x10;
    let is_announced =
        bytes.get(12..16) == Some(b"VP8X") && bytes.get(FLAGS).is_some_and(|f| f & ALPHA != 0);
    // Alpha has its place in front of the lossy pixels, where this stops.
    if !is_announced || coded::webp_frame(&bytes).is_none() {
        return bytes;
    }
    let mut bytes = Vec::from(bytes);
    bytes[FLAGS] &= !ALPHA;
    bytes.into()
}

struct WebPReader {
    bytes: Bytes,
    info: ImageInfo,
}

/// Checks the context whenever the decoder needs more of the file. The lossy decoder reads all of
/// it at the start and cannot be stopped later.
struct Checked<'a> {
    file: Cursor<Bytes>,
    ctx: DecodeCtx<'a>,
}

impl Read for Checked<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.ctx.check().map_err(io::Error::other)?;
        self.file.read(buf)
    }
}

impl Seek for Checked<'_> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.file.seek(to)
    }
}

type Reader<'a> = WebPDecoder<BufReader<Checked<'a>>>;

fn start<'a>(bytes: &Bytes, ctx: &DecodeCtx<'a>) -> Result<Reader<'a>, DecodeError> {
    let file = Checked {
        file: Cursor::new(bytes.clone()),
        ctx: *ctx,
    };
    let mut decoder = WebPDecoder::new(BufReader::new(file)).map_err(|e| map_error(e, ctx))?;
    // Holds for the chunks beside the pixels only.
    decoder.set_memory_limit(MAX_PROFILE as usize);
    Ok(decoder)
}

fn read_info(bytes: &Bytes, ctx: &DecodeCtx) -> Result<ImageInfo, DecodeError> {
    let mut decoder = start(bytes, ctx)?;
    let (width, height) = decoder.dimensions();
    let size = Size::new(width, height);
    ctx.limits.check_side(size)?;
    let alpha = if decoder.has_alpha() {
        Alpha::Straight
    } else {
        Alpha::Opaque
    };
    // Damage beside the pixels is no reason to refuse the picture.
    let profile = decoder.icc_profile().ok().flatten();
    let exif = decoder.exif_metadata().ok().flatten();
    ctx.check()?;
    let exif = exif
        .map(|block| ExifData::parse(&block))
        .unwrap_or_default();
    let color = match profile {
        Some(profile) => Some(ColorInfo::icc(profile)),
        None if exif.adobe_rgb => profile::adobe_rgb(),
        None => exif.srgb.then_some(ColorInfo::Srgb),
    };
    let frames = if decoder.is_animated() {
        decoder.num_frames()
    } else {
        1
    };
    Ok(ImageInfo {
        orientation: exif.orientation,
        color_assumed: color.is_none(),
        color: color.unwrap_or(ColorInfo::Srgb),
        frames: Some(frames),
        ..still(FORMAT, size, alpha)
    })
}

impl ImageReader for WebPReader {
    fn info(&self) -> &ImageInfo {
        &self.info
    }

    fn preview(&mut self, _: u32, _: &DecodeCtx) -> Result<Option<Decoded>, DecodeError> {
        Ok(None)
    }

    fn frames(self: Box<Self>) -> Option<Box<dyn FrameReader>> {
        let (cancel, limits) = (Cancel::new(), Limits::for_open());
        let ctx = DecodeCtx::new(&cancel, &limits);
        let frames = WebPFrames::new(self.bytes, self.info, &ctx).ok()??;
        Some(Box::new(frames))
    }

    /// Gives the first frame of an animation.
    fn decode(&mut self, req: &DecodeReq, ctx: &DecodeCtx) -> Result<Decoded, DecodeError> {
        if let Target::Region { .. } = req.target {
            return Err(no_regions(FORMAT));
        }
        if let Target::Fit { width, height } = req.target
            && ctx.limits.thumbnail
        {
            let small = coded::webp(&self.bytes, &self.info, width.max(height), ctx);
            ctx.check()?;
            if let Some(small) = small {
                return Ok(decoded(small, &self.info, true));
            }
        }
        let size = self.info.size;
        let mut decoder = start(&self.bytes, ctx)?;
        let has_alpha = self.info.alpha == Alpha::Straight;
        // Bytes per pixel that the crate allocates for itself.
        let working = match (decoder.is_animated(), decoder.is_lossy()) {
            // The canvas and one frame with its planes.
            (true, _) => 16,
            (false, true) => 2 + if has_alpha { 6 } else { 0 },
            (false, false) => 4,
        };
        let working = size.pixels() * working;
        // The crate computes the size of the canvas with 32 bits.
        let canvas = PixelFormat::Rgba8.bytes(size);
        if canvas > u32::MAX.into() {
            return Err(DecodeError::TooLarge {
                needed: canvas,
                allowed: u32::MAX.into(),
            });
        }
        ctx.limits.check_output(canvas + working)?;

        let mut pixels = PixelBuf::new(PixelFormat::Rgba8, size, self.info.alpha)?;
        pixels.color = self.info.color.clone();
        pixels.color_assumed = self.info.color_assumed;
        input::probe(working)?;
        let stored = if has_alpha { 4 } else { 3 };
        let len = size.pixels() as usize * stored;
        let out = &mut pixels.bytes_mut()[..len];
        decoder.read_image(out).map_err(|e| map_error(e, ctx))?;
        if !has_alpha {
            expand(&mut pixels)?;
        }
        ctx.check()?;
        decode_whole(pixels, &self.info, req.target, ctx)
    }
}

/// Turns RGB at the start of the buffer into RGBA that fills it, from the last row to the first.
pub(crate) fn expand(pixels: &mut PixelBuf) -> Result<(), DecodeError> {
    let width = pixels.width as usize;
    let mut row = crate::linear::zeroed::<u8>(width * 3)?;
    for y in (0..pixels.height as usize).rev() {
        let bytes = pixels.bytes_mut();
        row.copy_from_slice(&bytes[y * width * 3..][..width * 3]);
        let out = bytes[y * width * 4..][..width * 4].as_chunks_mut().0;
        for (out, [r, g, b]) in out.iter_mut().zip(row.as_chunks().0) {
            *out = [*r, *g, *b, 255];
        }
    }
    Ok(())
}

pub(crate) fn map_error(error: DecodingError, ctx: &DecodeCtx) -> DecodeError {
    // The crate may have wrapped the error of `Checked`, and only the context tells what it was.
    if let Err(stopped) = ctx.check() {
        return stopped;
    }
    match error {
        DecodingError::IoError(e) => e.into(),
        DecodingError::UnsupportedFeature(detail) => DecodeError::unsupported(FORMAT, detail),
        DecodingError::NotEnoughInitData => cut_off(),
        other => spoiled(other),
    }
}

#[cfg(test)]
mod tests {
    use fm_core::{Cancel, Limits, MemorySource};
    use fm_testkit::corpus_bytes;

    use super::*;
    use crate::rows::tests::decode;

    #[test]
    fn a_stopped_decode_is_told_from_damage() {
        let (cancel, mut limits) = (Cancel::new(), Limits::for_open());
        let source = Arc::new(MemorySource::new(corpus_bytes("lossless.webp")));
        let mut reader = WebP
            .open(source, &DecodeCtx::new(&cancel, &limits))
            .unwrap();
        limits.deadline = std::time::Instant::now();
        let late = reader.decode(&DecodeReq::FULL, &DecodeCtx::new(&cancel, &limits));
        assert!(matches!(late, Err(DecodeError::TimedOut)));
        cancel.cancel();
        let stopped = reader.decode(&DecodeReq::FULL, &DecodeCtx::new(&cancel, &limits));
        assert!(matches!(stopped, Err(DecodeError::Cancelled)));
    }

    #[test]
    fn alpha_that_is_only_announced_is_left_out() {
        let mut file = corpus_bytes("lossy-alpha.webp");
        let at = file.windows(4).position(|name| name == b"ALPH").unwrap();
        file[at..at + 4].copy_from_slice(b"JUNK");
        let picture = decode(&WebP, file, Target::Full).unwrap();
        assert_eq!(picture.base.alpha, Alpha::Opaque);
        assert_eq!(picture.base.size(), Size::new(97, 61));
    }

    #[test]
    fn working_memory_counts_against_the_limit() {
        let (cancel, mut limits) = (Cancel::new(), Limits::for_open());
        let source = Arc::new(MemorySource::new(corpus_bytes("lossless.webp")));
        let mut reader = WebP
            .open(source, &DecodeCtx::new(&cancel, &limits))
            .unwrap();
        limits.max_output_bytes = PixelFormat::Rgba8.bytes(reader.info().size);
        let refused = reader.decode(&DecodeReq::FULL, &DecodeCtx::new(&cancel, &limits));
        assert!(matches!(refused, Err(DecodeError::TooLarge { .. })));
    }
}
