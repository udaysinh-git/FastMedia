use std::io::BufReader;
use std::sync::Arc;

use ::png::{BitDepth, ColorType, DecodingError, InterlaceInfo, Reader, Transformations};
use fm_core::{
    Alpha, ByteSource, ColorInfo, DecodeCtx, DecodeError, DecodeReq, Decoded, Decoder, DecoderCaps,
    DecoderId, FormatId, ImageInfo, ImageReader, PixelBuf, PixelFormat, PixelStorage, Quality,
    Seekable, Size, Target,
};

use crate::exif::ExifData;

const FORMAT: FormatId = FormatId::Png;

pub struct Png;

impl Decoder for Png {
    fn id(&self) -> DecoderId {
        DecoderId("png.png")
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
        let info = read_info(&start(&*src, ctx)?, ctx)?;
        Ok(Box::new(PngReader { src, info }))
    }
}

struct PngReader {
    src: Arc<dyn ByteSource>,
    info: ImageInfo,
}

type Rows<'a> = Reader<BufReader<Seekable<'a>>>;

/// Reads everything in front of the pixels.
fn start<'a>(src: &'a dyn ByteSource, ctx: &DecodeCtx<'a>) -> Result<Rows<'a>, DecodeError> {
    ctx.check()?;
    ctx.limits.check_input(src.len().unwrap_or(0))?;
    let file = BufReader::new(Seekable::new(src, ctx.cancel));
    let limits = ::png::Limits {
        bytes: usize::try_from(ctx.limits.max_output_bytes).unwrap_or(usize::MAX),
    };
    let mut decoder = ::png::Decoder::new_with_limits(file, limits);
    decoder.set_ignore_text_chunk(true);
    // Palettes become RGB, 1 to 4 bits become 8, and tRNS becomes an alpha channel.
    decoder.set_transformations(Transformations::EXPAND);
    decoder.read_info().map_err(|e| map_error(e, ctx))
}

fn read_info(rows: &Rows, ctx: &DecodeCtx) -> Result<ImageInfo, DecodeError> {
    let header = rows.info();
    let size = Size::new(header.width, header.height);
    ctx.limits.check_side(size)?;
    // In the order of precedence that the PNG standard gives.
    let color = if let Some(cicp) = header.coding_independent_code_points {
        Some(ColorInfo::Cicp {
            primaries: cicp.color_primaries,
            transfer: cicp.transfer_function,
            matrix: cicp.matrix_coefficients,
            full_range: cicp.is_video_full_range_image,
        })
    } else if let Some(profile) = &header.icc_profile {
        Some(ColorInfo::icc(&**profile))
    } else {
        header.srgb.map(|_| ColorInfo::Srgb)
    };
    let exif = header.exif_metadata.as_deref().map(ExifData::parse);
    Ok(ImageInfo {
        format: FORMAT,
        size,
        orientation: exif.map(|e| e.orientation).unwrap_or_default(),
        bits_per_channel: header.bit_depth as u8,
        alpha: alpha(rows.output_color_type().0),
        color_assumed: color.is_none(),
        color: color.unwrap_or(ColorInfo::Srgb),
        pages: 1,
        frames: Some(header.animation_control.map_or(1, |a| a.num_frames.max(1))),
        has_gain_map: false,
    })
}

fn alpha(color: ColorType) -> Alpha {
    match color {
        ColorType::GrayscaleAlpha | ColorType::Rgba => Alpha::Straight,
        ColorType::Grayscale | ColorType::Rgb | ColorType::Indexed => Alpha::Opaque,
    }
}

impl ImageReader for PngReader {
    fn info(&self) -> &ImageInfo {
        &self.info
    }

    fn preview(&mut self, _: u32, _: &DecodeCtx) -> Result<Option<Decoded>, DecodeError> {
        Ok(None)
    }

    /// PNG has no reduced size, so `Target::Fit` gives the full picture.
    fn decode(&mut self, req: &DecodeReq, ctx: &DecodeCtx) -> Result<Decoded, DecodeError> {
        if let Target::Region { .. } = req.target {
            return Err(DecodeError::unsupported(FORMAT, "decoding of a region"));
        }
        let mut rows = start(&*self.src, ctx)?;
        let layout = Layout::new(rows.output_color_type());
        let size = self.info.size;
        let interlaced = rows.info().interlaced;
        let packed_bytes = size.pixels().saturating_mul(layout.packed_bytes as u64);
        let extra = if interlaced { packed_bytes } else { 0 };
        ctx.limits
            .check_output(layout.format.bytes(size).saturating_add(extra))?;

        let mut pixels = PixelBuf::new(layout.format, size, self.info.alpha)?;
        pixels.color = self.info.color.clone();
        pixels.color_assumed = self.info.color_assumed;
        let (rows_read, result) = if interlaced {
            let mut packed = PixelStorage::zeroed(packed_bytes)?;
            let done = read_interlaced(&mut rows, packed.as_mut_slice(), size, layout, ctx);
            layout.convert(packed.as_slice(), pixels.bytes_mut());
            done
        } else {
            read_rows(&mut rows, &mut pixels, layout, ctx)
        };

        let decoded = Decoded {
            base: Arc::new(pixels),
            gain_map: None,
            second_eye: None,
            orientation: self.info.orientation,
            full_size: self.info.full_size(),
            quality: Quality::Full,
        };
        match result {
            Ok(()) => Ok(decoded),
            Err(DecodeError::Damaged { detail, .. }) => Err(DecodeError::Damaged {
                detail,
                partial: (rows_read > 0).then(|| Box::new(decoded)),
            }),
            Err(e) => Err(e),
        }
    }
}

/// Returns the number of finished rows, also after an error.
fn read_rows(
    rows: &mut Rows,
    pixels: &mut PixelBuf,
    layout: Layout,
    ctx: &DecodeCtx,
) -> (u32, Result<(), DecodeError>) {
    let stride = pixels.stride as usize;
    for (y, out) in (0..).zip(pixels.bytes_mut().chunks_exact_mut(stride)) {
        if let Err(e) = ctx.check() {
            return (y, Err(e));
        }
        match rows.next_row() {
            Ok(Some(row)) => layout.convert(row.data(), out),
            Ok(None) => return (y, Err(DecodeError::damaged("rows are missing"))),
            Err(e) => return (y, Err(map_error(e, ctx))),
        }
    }
    (pixels.height, Ok(()))
}

/// Fills `packed` with rows in the layout of the file. Each pass is spread over the pixels that
/// later passes refine, so a file that ends early gives a coarse picture.
fn read_interlaced(
    rows: &mut Rows,
    packed: &mut [u8],
    size: Size,
    layout: Layout,
    ctx: &DecodeCtx,
) -> (u32, Result<(), DecodeError>) {
    let stride = size.width as usize * layout.packed_bytes;
    let bits = layout.packed_bytes as u8 * 8;
    let mut count = 0;
    loop {
        if let Err(e) = ctx.check() {
            return (count, Err(e));
        }
        match rows.next_interlaced_row() {
            Ok(Some(row)) => {
                if let InterlaceInfo::Adam7(pass) = row.interlace() {
                    ::png::splat_interlaced_row(packed, stride, row.data(), pass, bits);
                }
                count += 1;
            }
            Ok(None) => return (count, Ok(())),
            Err(e) => return (count, Err(map_error(e, ctx))),
        }
    }
}

fn map_error(error: DecodingError, ctx: &DecodeCtx) -> DecodeError {
    match error {
        DecodingError::IoError(e) => e.into(),
        DecodingError::LimitsExceeded => DecodeError::TooLarge {
            // The crate does not say how much it wanted.
            needed: ctx.limits.max_output_bytes.saturating_add(1),
            allowed: ctx.limits.max_output_bytes,
        },
        other => DecodeError::damaged(other.to_string()),
    }
}

/// How the pixels of the crate map to ours.
#[derive(Copy, Clone)]
struct Layout {
    color: ColorType,
    wide: bool,
    packed_bytes: usize,
    format: PixelFormat,
}

impl Layout {
    fn new((color, depth): (ColorType, BitDepth)) -> Self {
        let wide = depth == BitDepth::Sixteen;
        Self {
            color,
            wide,
            packed_bytes: color.samples() * if wide { 2 } else { 1 },
            format: match (color, wide) {
                (ColorType::Grayscale, false) => PixelFormat::Gray8,
                (ColorType::Grayscale, true) => PixelFormat::Gray16,
                (_, false) => PixelFormat::Rgba8,
                (_, true) => PixelFormat::Rgba16,
            },
        }
    }

    /// Converts any number of whole pixels.
    fn convert(self, from: &[u8], to: &mut [u8]) {
        if self.wide {
            let be = |bytes: &[u8; 2]| u16::from_be_bytes(*bytes).to_ne_bytes();
            spread(
                self.color,
                from.as_chunks().0,
                to.as_chunks_mut().0,
                be,
                [0xff; 2],
            );
        } else {
            match self.color {
                ColorType::Grayscale | ColorType::Rgba => {
                    let len = from.len().min(to.len());
                    to[..len].copy_from_slice(&from[..len]);
                }
                _ => spread(self.color, from, to, |byte| *byte, 0xff),
            }
        }
    }
}

/// Copies samples and adds the channels that RGBA has in addition.
fn spread<S: Copy>(
    color: ColorType,
    from: &[S],
    to: &mut [S],
    sample: impl Fn(&S) -> S,
    opaque: S,
) {
    match color {
        ColorType::Grayscale | ColorType::Rgba => {
            for (to, from) in to.iter_mut().zip(from) {
                *to = sample(from);
            }
        }
        // `EXPAND` leaves no indexed pictures.
        ColorType::Rgb | ColorType::Indexed => {
            for (to, [r, g, b]) in to.as_chunks_mut().0.iter_mut().zip(from.as_chunks().0) {
                *to = [sample(r), sample(g), sample(b), opaque];
            }
        }
        ColorType::GrayscaleAlpha => {
            for (to, [y, a]) in to.as_chunks_mut().0.iter_mut().zip(from.as_chunks().0) {
                *to = [sample(y), sample(y), sample(y), sample(a)];
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use fm_core::{Cancel, Limits, MemorySource};
    use fm_testkit::{ScriptedSource, corpus_bytes};

    use super::*;

    fn decode(file: Vec<u8>) -> Decoded {
        let (cancel, limits) = (Cancel::new(), Limits::for_open());
        let ctx = DecodeCtx::new(&cancel, &limits);
        let mut reader = Png.open(Arc::new(MemorySource::new(file)), &ctx).unwrap();
        reader.decode(&DecodeReq::FULL, &ctx).unwrap()
    }

    fn encode(
        color: ColorType,
        depth: BitDepth,
        data: &[u8],
        setup: impl Fn(&mut ::png::Encoder<'_, &mut Vec<u8>>),
    ) -> Vec<u8> {
        let mut file = Vec::new();
        let mut encoder = ::png::Encoder::new(&mut file, 2, 1);
        encoder.set_color(color);
        encoder.set_depth(depth);
        setup(&mut encoder);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(data).unwrap();
        writer.finish().unwrap();
        file
    }

    fn wide(values: &[u16]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_ne_bytes()).collect()
    }

    #[test]
    fn eight_bit_layouts() {
        let gray = decode(encode(
            ColorType::Grayscale,
            BitDepth::Eight,
            &[1, 2],
            |_| {},
        ));
        assert_eq!(gray.base.format, PixelFormat::Gray8);
        assert_eq!(gray.base.bytes(), [1, 2]);

        let rgb = [1, 2, 3, 4, 5, 6];
        let rgb = decode(encode(ColorType::Rgb, BitDepth::Eight, &rgb, |_| {}));
        assert_eq!(rgb.base.alpha, Alpha::Opaque);
        assert_eq!(rgb.base.bytes(), [1, 2, 3, 255, 4, 5, 6, 255]);

        let gray_alpha = [9, 0, 8, 128];
        let file = encode(
            ColorType::GrayscaleAlpha,
            BitDepth::Eight,
            &gray_alpha,
            |_| {},
        );
        let gray_alpha = decode(file);
        assert_eq!(gray_alpha.base.alpha, Alpha::Straight);
        assert_eq!(gray_alpha.base.bytes(), [9, 9, 9, 0, 8, 8, 8, 128]);
    }

    #[test]
    fn sixteen_bit_layouts() {
        let gray = [0x12, 0x34, 0xff, 0x00];
        let gray = decode(encode(
            ColorType::Grayscale,
            BitDepth::Sixteen,
            &gray,
            |_| {},
        ));
        assert_eq!(gray.base.format, PixelFormat::Gray16);
        assert_eq!(gray.base.bytes(), wide(&[0x1234, 0xff00]));

        let rgb = [0, 1, 0, 2, 0, 3, 1, 0, 2, 0, 3, 0];
        let rgb = decode(encode(ColorType::Rgb, BitDepth::Sixteen, &rgb, |_| {}));
        assert_eq!(rgb.base.format, PixelFormat::Rgba16);
        let expected = [1, 2, 3, 0xffff, 0x100, 0x200, 0x300, 0xffff];
        assert_eq!(rgb.base.bytes(), wide(&expected));
    }

    #[test]
    fn palettes_and_small_depths_expand() {
        let file = encode(ColorType::Indexed, BitDepth::One, &[0b0100_0000], |e| {
            e.set_palette(vec![10, 20, 30, 40, 50, 60]);
            e.set_trns(vec![0]);
        });
        let decoded = decode(file);
        assert_eq!(decoded.base.alpha, Alpha::Straight);
        assert_eq!(decoded.base.bytes(), [10, 20, 30, 0, 40, 50, 60, 255]);

        let file = encode(ColorType::Grayscale, BitDepth::Four, &[0x0f], |_| {});
        assert_eq!(decode(file).base.bytes(), [0, 255]);
    }

    #[test]
    fn colour_tags_are_read() {
        let plain = decode(encode(
            ColorType::Grayscale,
            BitDepth::Eight,
            &[1, 2],
            |_| {},
        ));
        assert_eq!(plain.base.color, ColorInfo::Srgb);
        assert!(plain.base.color_assumed);

        let tagged = decode(encode(
            ColorType::Grayscale,
            BitDepth::Eight,
            &[1, 2],
            |e| {
                e.set_source_srgb(::png::SrgbRenderingIntent::Perceptual);
            },
        ));
        assert_eq!(tagged.base.color, ColorInfo::Srgb);
        assert!(!tagged.base.color_assumed);
    }

    #[test]
    fn a_cancelled_decode_reads_no_further() {
        let source = Arc::new(
            ScriptedSource::new(corpus_bytes("c.png"))
                .short_reads(100)
                .cancel_at(1500),
        );
        let (cancel, limits) = (Cancel::new(), Limits::for_open());
        let ctx = DecodeCtx::new(&cancel, &limits);
        let src: Arc<dyn ByteSource> = source.clone();
        let mut reader = Png.open(src, &ctx).unwrap();
        let before = source.bytes_read();
        let result = reader.decode(&DecodeReq::FULL, &ctx);
        assert!(matches!(result, Err(DecodeError::Cancelled)));
        assert_eq!(source.bytes_read() - before, 1600);
    }

    /// The hook sits between two rows, so nothing depends on the file being read in pieces.
    #[test]
    fn a_missed_deadline_stops_the_rows() {
        let source = Arc::new(MemorySource::new(corpus_bytes("c.png")));
        let (cancel, limits) = (Cancel::new(), Limits::for_open());
        let mut pixels =
            PixelBuf::new(PixelFormat::Rgba8, Size::new(320, 200), Alpha::Straight).unwrap();
        let mut rows = start(&*source, &DecodeCtx::new(&cancel, &limits)).unwrap();
        let mut late = limits.clone();
        late.deadline = std::time::Instant::now();
        let layout = Layout::new(rows.output_color_type());
        let ctx = DecodeCtx::new(&cancel, &late);
        let (count, result) = read_rows(&mut rows, &mut pixels, layout, &ctx);
        assert_eq!(count, 0);
        assert!(matches!(result, Err(DecodeError::TimedOut)));
    }

    #[test]
    fn the_limit_holds_before_any_allocation() {
        let source = Arc::new(MemorySource::new(corpus_bytes("c.png")));
        let (cancel, mut limits) = (Cancel::new(), Limits::for_open());
        limits.max_output_bytes = 320 * 200 * 4 - 1;
        let ctx = DecodeCtx::new(&cancel, &limits);
        let mut reader = Png.open(source, &ctx).unwrap();
        let result = reader.decode(&DecodeReq::FULL, &ctx);
        let (needed, allowed) = (320 * 200 * 4, 320 * 200 * 4 - 1);
        assert!(matches!(
            result,
            Err(DecodeError::TooLarge { needed: n, allowed: a }) if (n, a) == (needed, allowed)
        ));
    }
}
