use std::io::Cursor;
use std::sync::Arc;
use std::time::Instant;

use bytes::Bytes;
use fm_color::Ink;
use fm_core::{
    Alpha, ByteSource, ColorInfo, DecodeCtx, DecodeError, DecodeReq, Decoded, Decoder, DecoderCaps,
    DecoderId, FormatId, ImageInfo, ImageReader, Orientation, PixelBuf, PixelFormat, PixelStorage,
    Quality, Size, Target,
};
use zune_jpeg::errors::DecodeErrors;
use zune_jpeg::zune_core::colorspace::ColorSpace;
use zune_jpeg::zune_core::options::DecoderOptions;
use zune_jpeg::{JpegDecoder, JpegScale};

use crate::exif::ExifData;
use crate::jpeg_small::{self, Miss};
use crate::rows::{cut_off, no_regions, spoiled};
use crate::{input, mpf, profile};

const FORMAT: FormatId = FormatId::Jpeg;

pub struct ZuneJpeg;

impl Decoder for ZuneJpeg {
    fn id(&self) -> DecoderId {
        DecoderId("jpeg.zune")
    }

    fn formats(&self) -> &'static [FormatId] {
        &[FORMAT]
    }

    fn caps(&self) -> DecoderCaps {
        DecoderCaps::SCALED | DecoderCaps::PREVIEW
    }

    fn open(
        &self,
        src: Arc<dyn ByteSource>,
        ctx: &DecodeCtx,
    ) -> Result<Box<dyn ImageReader>, DecodeError> {
        let bytes = input::read_whole(&*src, ctx)?;
        Ok(Box::new(JpegReader::new(bytes, ctx)?))
    }
}

/// The JPEG inside a file of another `format`, with its smaller versions. The file knows the
/// orientation unless the JPEG has its own.
pub(crate) fn embedded(
    bytes: Bytes,
    smaller: Vec<Bytes>,
    format: FormatId,
    orientation: Orientation,
    ctx: &DecodeCtx,
) -> Result<Box<dyn ImageReader>, DecodeError> {
    let mut reader = JpegReader::new(bytes, ctx)?;
    reader.info.format = format;
    if reader.info.orientation == Orientation::Normal {
        reader.info.orientation = orientation;
    }
    reader.previews.extend(smaller);
    Ok(Box::new(reader))
}

type Zune = JpegDecoder<Cursor<Bytes>>;

struct JpegReader {
    bytes: Bytes,
    info: ImageInfo,
    /// The files of the smaller versions, not checked yet.
    previews: Vec<Bytes>,
    input: ColorSpace,
    /// For CMYK with a profile.
    ink: Option<Ink>,
    /// Memory for coefficients that a progressive picture needs at any output size.
    coefficient_bytes: u64,
    lossless: bool,
    ends_early: bool,
}

impl JpegReader {
    fn new(bytes: Bytes, ctx: &DecodeCtx) -> Result<Self, DecodeError> {
        let mut decoder = decoder(&bytes, ColorSpace::RGBA, stop(ctx));
        decoder.decode_headers().map_err(|e| map_error(e, ctx))?;
        let missing = || DecodeError::damaged("no frame header");
        let header = decoder.info().ok_or_else(missing)?;
        let input = decoder.input_colorspace().ok_or_else(missing)?;
        let size = Size::new(header.width.into(), header.height.into());
        if size.is_empty() {
            return Err(DecodeError::unsupported(
                FORMAT,
                "height only after the scan",
            ));
        }
        ctx.limits.check_side(size)?;
        // zune-jpeg reads the header of such a file and fails only when it decodes.
        let lossless = header.sof.is_lossless();
        if header.pixel_density != 8 && !lossless {
            let detail = format!("{} bits per sample", header.pixel_density);
            return Err(DecodeError::unsupported(FORMAT, detail));
        }
        let known = [
            ColorSpace::Luma,
            ColorSpace::YCbCr,
            ColorSpace::RGB,
            ColorSpace::CMYK,
            ColorSpace::YCCK,
        ];
        if !known.contains(&input) {
            let detail = format!("{} colour components", header.components);
            return Err(DecodeError::unsupported(FORMAT, detail));
        }

        let exif = header.exif_data.as_deref().map(ExifData::parse);
        let exif = exif.unwrap_or_default();
        let index = header.multi_picture_information.as_deref();
        let index = index.zip(header.multi_picture_information_offset);
        let mut previews =
            index.map_or_else(Vec::new, |(block, at)| mpf::previews(&bytes, block, at));
        previews.extend(exif.thumbnail);
        let is_cmyk = matches!(input, ColorSpace::CMYK | ColorSpace::YCCK);
        let profile = decoder.icc_profile();
        let ink = { profile.as_deref() }
            .filter(|_| is_cmyk)
            .and_then(profile::ink);
        let color = match profile {
            // Without a good profile zune-jpeg turns the inks into RGB by a fixed rule.
            _ if is_cmyk => ink.is_some().then_some(ColorInfo::DisplayP3),
            Some(profile) => Some(ColorInfo::icc(profile)),
            None if exif.adobe_rgb => profile::adobe_rgb(),
            None => exif.srgb.then_some(ColorInfo::Srgb),
        };
        let coefficient_bytes = if decoder.buffers_all_coefficients() == Some(true) {
            coefficient_bytes(&mut decoder)
        } else {
            0
        };
        Ok(Self {
            info: ImageInfo {
                format: FORMAT,
                size,
                orientation: exif.orientation,
                bits_per_channel: header.pixel_density,
                alpha: Alpha::Opaque,
                color_assumed: color.is_none(),
                color: color.unwrap_or(ColorInfo::Srgb),
                pages: 1,
                frames: Some(1),
                has_gain_map: !header.gain_map_info.is_empty(),
            },
            previews,
            input,
            ink,
            coefficient_bytes,
            lossless,
            ends_early: !has_end_marker(&bytes),
            bytes,
        })
    }

    /// Returns `None` for a preview that is damaged or shows something else.
    fn show_preview(
        &self,
        reader: &JpegReader,
        min_edge: u32,
        ctx: &DecodeCtx,
    ) -> Result<Option<Decoded>, DecodeError> {
        // Large ones are common. Twice the size leaves enough for the next larger thumbnail.
        let target = if ctx.limits.thumbnail {
            Target::Fit {
                width: min_edge.saturating_mul(4),
                height: min_edge.saturating_mul(4),
            }
        } else {
            Target::Full
        };
        let small = match reader.decode_with(target, ctx, stop(ctx)) {
            Ok(small) => small.base,
            Err(e @ (DecodeError::Cancelled | DecodeError::TimedOut)) => return Err(e),
            Err(_) => return Ok(None),
        };
        let Some(mut pixels) = trim_bars(small, self.info.size)? else {
            return Ok(None);
        };
        // Cameras store the preview in the colours of the picture and add no profile to it.
        if pixels.color_assumed
            && let Some(pixels) = Arc::get_mut(&mut pixels)
        {
            pixels.color = self.info.color.clone();
            pixels.color_assumed = self.info.color_assumed;
        }
        Ok(Some(Decoded {
            base: pixels,
            gain_map: None,
            second_eye: None,
            orientation: self.info.orientation,
            full_size: self.info.full_size(),
            quality: Quality::Preview,
        }))
    }

    /// `stop` is asked before every row of MCUs, which is 8 or 16 rows of pixels.
    fn decode_with(
        &self,
        target: Target,
        ctx: &DecodeCtx,
        stop: impl Fn() -> bool + Send + Sync + 'static,
    ) -> Result<Decoded, DecodeError> {
        let stored = self.info.size;
        if ctx.limits.thumbnail
            && let Target::Fit { width, height } = target
            && let Some(small) = self.small(Size::new(width, height), ctx)?
        {
            return self.finished(small, true);
        }
        let scale = match target {
            Target::Full => None,
            Target::Fit { .. } if self.lossless => None,
            Target::Fit { width, height } => {
                let area = self.info.orientation.apply(Size::new(width, height));
                pick_scale(stored, area)
            }
            Target::Region { .. } => return Err(no_regions(FORMAT)),
        };
        let size = scale.map_or(stored, |s| scaled(stored, s));
        // The conversion from RGB to RGBA is missing in zune-jpeg for all but lossless files.
        let expand = self.input == ColorSpace::RGB;
        let (format, output) = match self.input {
            ColorSpace::Luma => (PixelFormat::Gray8, ColorSpace::Luma),
            ColorSpace::RGB => (PixelFormat::Rgba8, ColorSpace::RGB),
            _ if self.ink.is_some() => (PixelFormat::Rgba8, ColorSpace::CMYK),
            _ => (PixelFormat::Rgba8, ColorSpace::RGBA),
        };
        let rgb_bytes = if expand { size.pixels() * 3 } else { 0 };
        ctx.limits
            .check_output(format.bytes(size) + rgb_bytes + self.coefficient_bytes)?;

        let mut pixels = PixelBuf::new(format, size, Alpha::Opaque)?;
        pixels.color = self.info.color.clone();
        pixels.color_assumed = self.info.color_assumed;
        let mut decoder = decoder(&self.bytes, output, stop);
        let mut run = |out: &mut [u8]| {
            match scale {
                Some(scale) => decoder.decode_scaled_into(scale, out),
                None => decoder.decode_into(out),
            }
            .map_err(|e| map_error(e, ctx))
        };
        if expand {
            let mut rgb = PixelStorage::zeroed(rgb_bytes)?;
            run(rgb.as_mut_slice())?;
            let (from, _) = rgb.as_slice().as_chunks::<3>();
            let (to, _) = pixels.bytes_mut().as_chunks_mut::<4>();
            for (to, [r, g, b]) in to.iter_mut().zip(from) {
                *to = [*r, *g, *b, 255];
            }
        } else {
            run(pixels.bytes_mut())?;
        }
        if let Some(ink) = &self.ink {
            print(ink, pixels.bytes_mut(), ctx)?;
        }

        self.finished(pixels, scale.is_some())
    }

    /// For a thumbnail, with at least half of the sides that the picture has in `area`. `None`
    /// when the file needs the general decoder.
    fn small(&self, area: Size, ctx: &DecodeCtx) -> Result<Option<PixelBuf>, DecodeError> {
        let is_gray = match self.input {
            ColorSpace::Luma => true,
            ColorSpace::YCbCr => false,
            _ => return Ok(None),
        };
        if self.lossless {
            return Ok(None);
        }
        let stored = self.info.size;
        let area = self.info.orientation.apply(area);
        let area = Size::new(area.width.div_ceil(2), area.height.div_ceil(2));
        let scales = [
            (1, JpegScale::Eighth),
            (2, JpegScale::Quarter),
            (4, JpegScale::Half),
        ];
        let Some((side, size)) = { scales.into_iter() }
            .map(|(side, scale)| (side, scaled(stored, scale)))
            .find(|(_, size)| size.width >= area.width || size.height >= area.height)
        else {
            return Ok(None);
        };
        let format = if is_gray {
            PixelFormat::Gray8
        } else {
            PixelFormat::Rgba8
        };
        // The planes have two bytes for each pixel at most.
        ctx.limits
            .check_output(format.bytes(size) + size.pixels() * 6)?;
        let mut pixels = PixelBuf::new(format, size, Alpha::Opaque)?;
        pixels.color = self.info.color.clone();
        pixels.color_assumed = self.info.color_assumed;
        let stop = stop(ctx);
        let out = pixels.bytes_mut();
        match jpeg_small::decode(&self.bytes, stored, side, is_gray, out, &stop) {
            Ok(()) => Ok(Some(pixels)),
            Err(Miss::Unknown) => Ok(None),
            Err(Miss::Stopped) => Err(ctx.check().err().unwrap_or(DecodeError::Cancelled)),
        }
    }

    fn finished(&self, pixels: PixelBuf, is_reduced: bool) -> Result<Decoded, DecodeError> {
        let decoded = Decoded {
            base: Arc::new(pixels),
            gain_map: None,
            second_eye: None,
            orientation: self.info.orientation,
            full_size: self.info.full_size(),
            quality: if is_reduced {
                Quality::Fit
            } else {
                Quality::Full
            },
        };
        if self.ends_early {
            return Err(DecodeError::Damaged {
                detail: "the file ends too early".into(),
                partial: Some(Box::new(decoded)),
            });
        }
        Ok(decoded)
    }
}

impl ImageReader for JpegReader {
    fn info(&self) -> &ImageInfo {
        &self.info
    }

    fn preview(&mut self, min_edge: u32, ctx: &DecodeCtx) -> Result<Option<Decoded>, DecodeError> {
        let mut readers = Vec::new();
        for bytes in &self.previews {
            // A broken preview is no reason to refuse the picture.
            match JpegReader::new(bytes.clone(), ctx) {
                Ok(reader) => readers.push(reader),
                Err(e @ (DecodeError::Cancelled | DecodeError::TimedOut)) => return Err(e),
                Err(_) => {}
            }
        }
        // The smallest that is large enough, then the others from large to small.
        readers.sort_by_key(|reader| {
            let edge = reader.info.size.long_edge();
            let too_small = edge < min_edge;
            (too_small, if too_small { u32::MAX - edge } else { edge })
        });
        for reader in readers {
            if let Some(preview) = self.show_preview(&reader, min_edge, ctx)? {
                return Ok(Some(preview));
            }
        }
        Ok(None)
    }

    fn decode(&mut self, req: &DecodeReq, ctx: &DecodeCtx) -> Result<Decoded, DecodeError> {
        ctx.check()?;
        self.decode_with(req.target, ctx, stop(ctx))
    }
}

/// Gives the pixels the colours that the inks have on paper. Files store light, so 0 is full ink.
fn print(ink: &Ink, pixels: &mut [u8], ctx: &DecodeCtx) -> Result<(), DecodeError> {
    const PART: usize = 4096;
    let mut values = [[0.0; 4]; PART];
    for pixels in pixels.as_chunks_mut::<4>().0.chunks_mut(PART) {
        ctx.check()?;
        let values = &mut values[..pixels.len()];
        for (value, pixel) in values.iter_mut().zip(&*pixels) {
            *value = pixel.map(|light| f32::from(255 - light) / 255.0);
        }
        ink.convert(values);
        for (pixel, value) in pixels.iter_mut().zip(values) {
            *pixel = value.map(|v| (v * 255.0).round() as u8);
        }
    }
    Ok(())
}

/// The checks of `DecodeCtx::check` in a form that zune-jpeg can keep.
fn stop(ctx: &DecodeCtx) -> impl Fn() -> bool + Send + Sync + 'static {
    let cancel = ctx.cancel.clone();
    let deadline = ctx.limits.deadline;
    move || cancel.is_cancelled() || Instant::now() >= deadline
}

fn decoder(
    bytes: &Bytes,
    output: ColorSpace,
    stop: impl Fn() -> bool + Send + Sync + 'static,
) -> Zune {
    // The sides are checked against our own limits.
    let options = DecoderOptions::new_fast()
        .set_max_width(u16::MAX.into())
        .set_max_height(u16::MAX.into())
        .jpeg_set_out_colorspace(output);
    let mut decoder = JpegDecoder::new_with_options(Cursor::new(bytes.clone()), options);
    decoder.set_cancel(stop);
    decoder.set_cancel_interval(1);
    decoder
}

fn map_error(error: DecodeErrors, ctx: &DecodeCtx) -> DecodeError {
    match error {
        DecodeErrors::Cancelled => ctx.check().err().unwrap_or(DecodeError::Cancelled),
        DecodeErrors::Unsupported(scheme) => {
            DecodeError::unsupported(FORMAT, format!("{scheme:?}"))
        }
        // The only form in which zune-jpeg reports a sample size that it does not know.
        DecodeErrors::SofError(detail) if detail.starts_with("Unsupported") => {
            DecodeError::unsupported(FORMAT, detail)
        }
        DecodeErrors::ZeroError => DecodeError::damaged("the picture has no pixels"),
        other if other.is_recoverable_eof() => cut_off(),
        other => spoiled(other),
    }
}

/// zune-jpeg keeps two bytes per coefficient for whole blocks of every component.
fn coefficient_bytes(decoder: &mut Zune) -> u64 {
    let raw = decoder.raw_output();
    let planes = raw.layout().unwrap_or_default();
    planes.iter().map(|p| p.byte_size as u64 * 2).sum()
}

/// The smallest scale whose result still covers the picture fitted into `area`, or `None` for
/// full size. Both sizes are in stored orientation.
fn pick_scale(stored: Size, area: Size) -> Option<JpegScale> {
    const SCALES: [JpegScale; 7] = [
        JpegScale::Eighth,
        JpegScale::Quarter,
        JpegScale::ThreeEighths,
        JpegScale::Half,
        JpegScale::FiveEighths,
        JpegScale::ThreeQuarters,
        JpegScale::SevenEighths,
    ];
    // The fitted picture touches the area on one axis. Covering that axis covers both, because
    // the result has the same shape.
    SCALES.into_iter().find(|scale| {
        let out = scaled(stored, *scale);
        out.width >= area.width || out.height >= area.height
    })
}

/// zune-jpeg rounds up.
fn scaled(stored: Size, scale: JpegScale) -> Size {
    let side = |side: u32| (side * scale.numerator() as u32).div_ceil(scale.denominator() as u32);
    Size::new(side(stored.width), side(stored.height))
}

/// Looks for the end marker behind the header. Inside a scan every 0xff is followed by zero or a
/// restart marker, so the marker cannot be picture data.
fn has_end_marker(bytes: &[u8]) -> bool {
    let scan = first_scan(bytes).unwrap_or(0);
    bytes[scan..].windows(2).rev().any(|w| w == [0xff, 0xd9])
}

/// Offset of the first start of scan marker.
fn first_scan(bytes: &[u8]) -> Option<usize> {
    let mut at = 2;
    loop {
        match *bytes.get(at..)? {
            [0xff, 0xda, ..] => return Some(at),
            // Any number of 0xff may stand before a marker.
            [0xff, 0xff, ..] => at += 1,
            [0xff, 0x01 | 0xd0..=0xd8, ..] => at += 2,
            [0xff, _, high, low, ..] => at += 2 + usize::from(u16::from_be_bytes([high, low])),
            [_, _, ..] => at += 1,
            _ => return None,
        }
    }
}

/// Makes a thumbnail fit the shape of its picture. Cameras store 160 x 120 for every shape and
/// fill the rest with black. Returns `None` for a thumbnail of some other picture.
fn trim_bars(small: Arc<PixelBuf>, full: Size) -> Result<Option<Arc<PixelBuf>>, DecodeError> {
    let (sw, sh) = (f64::from(small.width), f64::from(small.height));
    let ratio = f64::from(full.width) / f64::from(full.height);
    let off = sw / sh / ratio;
    // One pixel of rounding is more than 2% on a very narrow thumbnail.
    let tolerance = (1.0 / sw.min(sh)).max(0.02);
    if (off - 1.0).abs() <= tolerance {
        return Ok(Some(small));
    }
    let (width, height) = if off < 1.0 {
        (small.width, (sw / ratio).round() as u32)
    } else {
        ((sh * ratio).round() as u32, small.height)
    };
    if width == 0 || height == 0 {
        return Ok(None);
    }
    let (left, top) = ((small.width - width) / 2, (small.height - height) / 2);
    let bars_are_black = (0..small.height).all(|y| {
        // JPEG smears the edge of the picture into the block it shares with the bar.
        let inside_y = (top.saturating_sub(4)..top + height + 4).contains(&y);
        (0..small.width).all(|x| {
            let inside_x = (left.saturating_sub(4)..left + width + 4).contains(&x);
            (inside_x && inside_y) || is_black(&small, x, y)
        })
    });
    if !bars_are_black {
        return Ok(None);
    }
    let mut cut = PixelBuf::new(small.format, Size::new(width, height), small.alpha)?;
    cut.color = small.color.clone();
    cut.color_assumed = small.color_assumed;
    let bpp = small.format.block_bytes() as usize;
    let row_bytes = width as usize * bpp;
    for (y, row) in (top..).zip(cut.bytes_mut().chunks_exact_mut(row_bytes)) {
        row.copy_from_slice(&small.row(y)[left as usize * bpp..][..row_bytes]);
    }
    Ok(Some(Arc::new(cut)))
}

fn is_black(pixels: &PixelBuf, x: u32, y: u32) -> bool {
    let bpp = pixels.format.block_bytes() as usize;
    let pixel = &pixels.row(y)[x as usize * bpp..][..bpp];
    pixel.iter().take(3).all(|channel| *channel < 24)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use fm_core::{Cancel, Limits, MemorySource};
    use fm_testkit::corpus_bytes;

    use super::*;

    fn reader(name: &str) -> JpegReader {
        let (cancel, limits) = (Cancel::new(), Limits::for_open());
        JpegReader::new(corpus_bytes(name).into(), &DecodeCtx::new(&cancel, &limits)).unwrap()
    }

    /// Decodes with a hook that stops at call number `at`. Returns the calls that were made.
    fn count_calls(name: &str, target: Target, at: u32) -> (u32, Result<Decoded, DecodeError>) {
        let (cancel, limits) = (Cancel::new(), Limits::for_open());
        let ctx = DecodeCtx::new(&cancel, &limits);
        let calls = Arc::new(AtomicU32::new(0));
        let seen = Arc::clone(&calls);
        let stop = move || seen.fetch_add(1, Ordering::Relaxed) + 1 >= at;
        let result = reader(name).decode_with(target, &ctx, stop);
        (calls.load(Ordering::Relaxed), result)
    }

    #[test]
    fn a_cancelled_decode_returns_within_one_band() {
        let fit = Target::Fit {
            width: 160,
            height: 160,
        };
        // 480 rows in MCUs of 16. The baseline and the progressive decoder have their own loops.
        for (name, target) in [
            ("a.jpg", Target::Full),
            ("a.jpg", fit),
            ("b.jpg", Target::Full),
            ("b.jpg", fit),
        ] {
            let (calls, result) = count_calls(name, target, u32::MAX);
            assert!(result.is_ok());
            assert!(calls >= 30, "{name} {target:?}: {calls} checks");
            for at in [1, 12, calls / 2, calls] {
                let (made, result) = count_calls(name, target, at);
                assert!(matches!(result, Err(DecodeError::Cancelled)));
                assert_eq!(made, at, "{name} {target:?} went on after the stop");
            }
        }
    }

    #[test]
    fn a_missed_deadline_is_told_from_a_cancel() {
        let mut limits = Limits::for_open();
        let mut reader = reader("a.jpg");
        limits.deadline = Instant::now();
        let cancel = Cancel::new();
        let ctx = DecodeCtx::new(&cancel, &limits);
        let late = reader.decode(&DecodeReq::FULL, &ctx);
        assert!(matches!(late, Err(DecodeError::TimedOut)));
    }

    #[test]
    fn the_smallest_sufficient_scale_is_picked() {
        let camera = Size::new(6000, 4000);
        let pick = |w, h| pick_scale(camera, Size::new(w, h));
        assert_eq!(pick(1500, 960), Some(JpegScale::Quarter));
        assert_eq!(pick(1500, 1000), Some(JpegScale::Quarter));
        assert_eq!(pick(1501, 1001), Some(JpegScale::ThreeEighths));
        assert_eq!(pick(160, 160), Some(JpegScale::Eighth));
        assert_eq!(pick(5251, 3501), None);
        assert_eq!(pick(9000, 9000), None);
        // A wide area limits the picture by its height only.
        assert_eq!(pick(5000, 500), Some(JpegScale::Eighth));
    }

    #[test]
    fn progressive_pictures_count_their_coefficients() {
        assert_eq!(reader("a.jpg").coefficient_bytes, 0);
        assert_eq!(reader("b.jpg").coefficient_bytes, 640 * 480 * 3);
        let mut limits = Limits::for_open();
        limits.max_output_bytes = 640 * 480 * 3 - 1;
        let cancel = Cancel::new();
        let ctx = DecodeCtx::new(&cancel, &limits);
        let small = DecodeReq::fit(Size::new(60, 60));
        let refused = reader("b.jpg").decode(&small, &ctx);
        assert!(matches!(refused, Err(DecodeError::TooLarge { .. })));
        assert!(reader("a.jpg").decode(&small, &ctx).is_ok());
    }

    /// Every pixel of a reduced picture is the average of its pixels in the full one.
    #[test]
    fn thumbnails_match_the_full_picture() {
        let cancel = Cancel::new();
        let (open, small) = (Limits::for_open(), Limits::for_thumbnail());
        for name in [
            "a.jpg",
            "b.jpg",
            "tile.jpg",
            "odd.jpg",
            "gray.jpg",
            "icc.jpg",
            "adobe-rgb.jpg",
        ] {
            let reader = reader(name);
            let ctx = DecodeCtx::new(&cancel, &open);
            let full = reader.decode_with(Target::Full, &ctx, || false).unwrap();
            let ctx = DecodeCtx::new(&cancel, &small);
            for side in [1, 2, 4] {
                if side > 1 && name == "b.jpg" {
                    continue; // Progressive files have a quick way to the averages only.
                }
                let width = (reader.info.size.width * side).div_ceil(8);
                let area = reader.info.orientation.apply(Size::new(2 * width, 9999));
                let found = reader.small(area, &ctx).unwrap().expect(name);
                assert_eq!(found.width, width, "{name}");
                assert_eq!(found.format, full.base.format);
                let step = 8 / side;
                let bytes = found.format.block_bytes();
                let (mut sum, mut count, mut most) = (0, 0, 0);
                for y in 0..reader.info.size.height / step {
                    for at in 0..reader.info.size.width / step * bytes {
                        let (x, channel) = (at / bytes * step, at % bytes);
                        let block: u32 = (0..step * step)
                            .map(|i| {
                                let row = full.base.row(y * step + i / step);
                                u32::from(row[((x + i % step) * bytes + channel) as usize])
                            })
                            .sum();
                        let average = (block / (step * step)) as u8;
                        let far = u32::from(average.abs_diff(found.row(y)[at as usize]));
                        (sum, count, most) = (sum + far, count + 1, most.max(far));
                    }
                }
                let mean = f64::from(sum) / f64::from(count);
                // The other files are rainbows of 97 pixels with colours for every second one, of
                // which a quarter of the size cannot show more.
                let allowed = match side {
                    _ if reader.info.size.width >= 320 => 1.5,
                    4 => 8.0,
                    _ => 14.0,
                };
                assert!(mean < allowed, "{name} with {side}: {mean}, at most {most}");
            }
        }
    }

    #[test]
    fn a_progressive_thumbnail_needs_no_memory_for_details() {
        let mut limits = Limits::for_thumbnail();
        limits.max_output_bytes = 80 * 60 * 10;
        let cancel = Cancel::new();
        let ctx = DecodeCtx::new(&cancel, &limits);
        let small = reader("b.jpg").decode(&DecodeReq::fit(Size::new(120, 160)), &ctx);
        assert_eq!(small.unwrap().base.size(), Size::new(80, 60));
    }

    #[test]
    fn a_damaged_thumbnail_comes_from_the_general_decoder() {
        let (cancel, limits) = (Cancel::new(), Limits::for_thumbnail());
        let ctx = DecodeCtx::new(&cancel, &limits);
        let bytes = corpus_bytes("a.jpg");
        let cut = bytes[..bytes.len() / 2].to_vec();
        let reader = JpegReader::new(cut.into(), &ctx).unwrap();
        assert!(reader.small(Size::new(160, 120), &ctx).unwrap().is_none());
        let result = reader.decode_with(
            Target::Fit {
                width: 160,
                height: 120,
            },
            &ctx,
            || false,
        );
        assert!(matches!(
            result,
            Err(DecodeError::Damaged {
                partial: Some(_),
                ..
            })
        ));
    }

    #[test]
    fn end_marker_in_the_header_does_not_count() {
        let bytes = corpus_bytes("b.jpg");
        assert!(has_end_marker(&bytes));
        // The thumbnail inside the EXIF block has an end marker of its own.
        let cut = &bytes[..bytes.len() - 2];
        assert!(cut.windows(2).any(|w| w == [0xff, 0xd9]));
        assert!(!has_end_marker(cut));
    }

    fn gray(width: u32, height: u32, value: impl Fn(u32, u32) -> u8) -> Arc<PixelBuf> {
        let size = Size::new(width, height);
        let mut pixels = PixelBuf::new(PixelFormat::Gray8, size, Alpha::Opaque).unwrap();
        for (i, byte) in (0..).zip(pixels.bytes_mut()) {
            *byte = value(i % width, i / width);
        }
        Arc::new(pixels)
    }

    #[test]
    fn black_bars_are_cut_off() {
        let bars = |_, y| if (15..105).contains(&y) { 200 } else { 3 };
        let wide = Size::new(1920, 1080);
        let cut = trim_bars(gray(160, 120, bars), wide).unwrap().unwrap();
        assert_eq!(cut.size(), Size::new(160, 90));
        assert!(cut.bytes().iter().all(|b| *b == 200));

        let pillars = |x, _| if (40..120).contains(&x) { 200 } else { 0 };
        let tall = Size::new(1000, 1500);
        let cut = trim_bars(gray(160, 120, pillars), tall).unwrap().unwrap();
        assert_eq!(cut.size(), Size::new(80, 120));
        assert!(cut.bytes().iter().all(|b| *b == 200));
    }

    #[test]
    fn thumbnails_of_another_shape_are_dropped() {
        let wide = Size::new(1920, 1080);
        assert!(
            trim_bars(gray(160, 120, |_, _| 200), wide)
                .unwrap()
                .is_none()
        );
        let one_bar = |_, y| if y < 100 { 200 } else { 0 };
        assert!(trim_bars(gray(160, 120, one_bar), wide).unwrap().is_none());
        // 1.5 against 1.49 is rounding.
        let same = trim_bars(gray(160, 107, |_, _| 200), Size::new(6000, 4000));
        assert_eq!(same.unwrap().unwrap().height, 107);
    }

    #[test]
    fn twelve_bits_are_unsupported_and_not_damaged() {
        let mut bytes = corpus_bytes("a.jpg");
        let frame = bytes.windows(2).position(|w| w == [0xff, 0xc0]).unwrap();
        // Only extended sequential files may have 12 bits. Nothing may have 11.
        for (marker, bits) in [(0xc1, 12), (0xc0, 11)] {
            bytes[frame + 1] = marker;
            bytes[frame + 4] = bits;
            let (cancel, limits) = (Cancel::new(), Limits::for_open());
            let ctx = DecodeCtx::new(&cancel, &limits);
            let result = JpegReader::new(bytes.clone().into(), &ctx);
            let error = result.map(|_| ()).unwrap_err();
            assert!(matches!(error, DecodeError::Unsupported { .. }), "{error}");
        }
    }

    #[test]
    fn opens_through_the_trait() {
        let (cancel, limits) = (Cancel::new(), Limits::for_open());
        let source = Arc::new(MemorySource::new(corpus_bytes("a.jpg")));
        let reader = ZuneJpeg.open(source, &DecodeCtx::new(&cancel, &limits));
        assert_eq!(reader.unwrap().info().size, Size::new(640, 480));
    }

    #[test]
    fn a_print_profile_gives_the_colours() {
        let file = corpus_bytes("cmyk.jpg");
        let mut with_profile = file[..2].to_vec();
        let profile = crate::profile::tests::cmyk_profile();
        with_profile.extend([0xff, 0xe2]);
        with_profile.extend((profile.len() as u16 + 16).to_be_bytes());
        with_profile.extend(b"ICC_PROFILE\0\x01\x01");
        with_profile.extend(profile);
        with_profile.extend(&file[2..]);
        let shown = |file: Vec<u8>| crate::rows::tests::decode(&ZuneJpeg, file, Target::Full);
        let (plain, printed) = (shown(file).unwrap().base, shown(with_profile).unwrap().base);
        assert_eq!(
            (&plain.color, plain.color_assumed),
            (&ColorInfo::Srgb, true)
        );
        assert_eq!(
            (&printed.color, printed.color_assumed),
            (&ColorInfo::DisplayP3, false)
        );
        assert_ne!(plain.bytes(), printed.bytes());
        let is_opaque =
            |pixels: &PixelBuf| pixels.bytes().iter().skip(3).step_by(4).all(|a| *a == 255);
        assert!(is_opaque(&plain) && is_opaque(&printed));
    }
}
