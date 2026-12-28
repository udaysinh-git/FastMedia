use std::io::BufReader;
use std::sync::Arc;

use ::png::{
    BitDepth, ColorType, DecodingError, InterlaceInfo, Reader, ScaledFloat, Transformations,
};
use fm_core::{
    Alpha, ByteSource, Cancel, ColorInfo, DecodeCtx, DecodeError, DecodeReq, Decoded, Decoder,
    DecoderCaps, DecoderId, FormatId, FrameReader, ImageInfo, ImageReader, Limits, PixelFormat,
    PixelStorage, Seekable, Size,
};

use crate::anim::PngFrames;
use crate::exif::ExifData;
use crate::input;
use crate::png_whole::WholeRows;
use crate::profile::{self, MAX_PROFILE, Primaries};
use crate::rows::{Shape, decode_rows, still};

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
        // A profile that is larger than any real one is left out.
        let rows = match start(&*src, Some(MAX_PROFILE), ctx) {
            Err(DecodeError::TooLarge { .. }) => start(&*src, None, ctx)?,
            other => other?,
        };
        let info = read_info(&rows, &*src, ctx)?;
        drop(rows);
        Ok(Box::new(PngReader { src, info }))
    }
}

struct PngReader {
    src: Arc<dyn ByteSource>,
    info: ImageInfo,
}

type Rows<'a> = Reader<BufReader<Seekable<'a>>>;

/// Reads everything in front of the pixels. Without `limit` the colour profile is skipped, with
/// it the chunks may use that many bytes.
fn start<'a>(
    src: &'a dyn ByteSource,
    limit: Option<u64>,
    ctx: &DecodeCtx<'a>,
) -> Result<Rows<'a>, DecodeError> {
    ctx.check()?;
    ctx.limits.check_input(src.len().unwrap_or(0))?;
    let file = BufReader::new(Seekable::new(src, ctx.cancel));
    let bytes = |bytes: u64| ::png::Limits {
        bytes: usize::try_from(bytes).unwrap_or(usize::MAX),
    };
    let mut decoder = ::png::Decoder::new_with_limits(file, bytes(ctx.limits.max_output_bytes));
    // Sums over the whole file take time, and a damaged thumbnail does no harm.
    decoder.ignore_checksums(ctx.limits.thumbnail);
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(limit.is_none());
    // Palettes become RGB, 1 to 4 bits become 8, and tRNS becomes an alpha channel.
    decoder.set_transformations(Transformations::EXPAND);
    if let Some(limit) = limit {
        let header = decoder.read_header_info().map_err(|e| map_error(e, ctx))?;
        // The crate takes the memory for one row from the same limit.
        let row = u64::from(header.width) * 8;
        decoder.set_limits(bytes(limit + row));
    }
    decoder.read_info().map_err(|e| map_error(e, ctx))
}

fn read_info(rows: &Rows, src: &dyn ByteSource, ctx: &DecodeCtx) -> Result<ImageInfo, DecodeError> {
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
    } else if header.srgb.is_some() {
        Some(ColorInfo::Srgb)
    } else {
        gamma_and_primaries(header)
    };
    let exif = match header.exif_metadata.as_deref() {
        Some(block) => Some(ExifData::parse(block)),
        None => exif_after_pixels(src, ctx)?,
    };
    Ok(ImageInfo {
        size,
        orientation: exif.map(|e| e.orientation).unwrap_or_default(),
        bits_per_channel: header.bit_depth as u8,
        color_assumed: color.is_none(),
        color: color.unwrap_or(ColorInfo::Srgb),
        frames: Some(header.animation_control.map_or(1, |a| a.num_frames.max(1))),
        ..still(FORMAT, size, alpha(rows.output_color_type().0))
    })
}

/// The colours that `gAMA` and `cHRM` describe.
fn gamma_and_primaries(header: &::png::Info) -> Option<ColorInfo> {
    let point =
        |(x, y): (ScaledFloat, ScaledFloat)| [x, y].map(|v| f64::from(v.into_scaled()) / 100_000.0);
    let primaries = header.chrm_chunk.map(|c| Primaries {
        white: point(c.white),
        red: point(c.red),
        green: point(c.green),
        blue: point(c.blue),
    });
    let gamma = header.gama_chunk;
    let gamma = gamma.map(|g| f64::from(g.into_scaled()) / 100_000.0);
    if primaries.is_none() && gamma.is_none() {
        return None;
    }
    profile::from_png(gamma, primaries)
}

/// The standard allows `eXIf` behind the pixels too. The search reads the header of every chunk,
/// so it is left out for files that are not on this machine.
fn exif_after_pixels(
    src: &dyn ByteSource,
    ctx: &DecodeCtx,
) -> Result<Option<ExifData>, DecodeError> {
    const MAX_EXIF: u32 = 1 << 20;
    if src.whole().is_none() && src.local_path().is_none() {
        return Ok(None);
    }
    let mut at = 8;
    let mut pixels_seen = false;
    loop {
        let mut header = [0; 8];
        if input::fill(src, at, &mut header, ctx)? < header.len() {
            return Ok(None);
        }
        let [a, b, c, d, name @ ..] = header;
        let len = u32::from_be_bytes([a, b, c, d]);
        match &name {
            b"IDAT" => pixels_seen = true,
            b"eXIf" if pixels_seen && len <= MAX_EXIF => {
                let mut block = vec![0; len as usize];
                let count = input::fill(src, at + 8, &mut block, ctx)?;
                return Ok(Some(ExifData::parse(&block[..count])));
            }
            b"IEND" => return Ok(None),
            _ => {}
        }
        // Length, name and checksum take 12 bytes.
        at += u64::from(len) + 12;
    }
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

    fn frames(self: Box<Self>) -> Option<Box<dyn FrameReader>> {
        let (cancel, limits) = (Cancel::new(), Limits::for_open());
        let ctx = DecodeCtx::new(&cancel, &limits);
        let bytes = input::read_whole(&*self.src, &ctx).ok()?;
        let frames = PngFrames::new(bytes, self.info, &ctx).ok()??;
        Some(Box::new(frames))
    }

    /// PNG has no reduced size, so `Target::Fit` gives the full picture unless it is too large.
    fn decode(&mut self, req: &DecodeReq, ctx: &DecodeCtx) -> Result<Decoded, DecodeError> {
        let mut rows = start(&*self.src, None, ctx)?;
        let layout = Layout::new(rows.output_color_type());
        let size = self.info.size;
        let mut shape = Shape::new(layout.format);
        if let Some(mut whole) = self.whole(&rows, layout, ctx) {
            drop(rows);
            return decode_rows(&self.info, shape, req.target, ctx, |_, out| {
                let row = whole.next();
                let row = row.ok_or_else(|| DecodeError::damaged("a row with no known filter"))?;
                layout.convert(row, out);
                Ok(())
            });
        }
        if !rows.info().interlaced {
            return decode_rows(&self.info, shape, req.target, ctx, |_, out| {
                read_row(&mut rows, layout, out, ctx)
            });
        }

        shape.working_bytes = size.pixels().saturating_mul(layout.packed_bytes as u64);
        ctx.limits.check_output(shape.working_bytes)?;
        let mut packed = PixelStorage::zeroed(shape.working_bytes)?;
        let (rows_read, result) =
            read_interlaced(&mut rows, packed.as_mut_slice(), size, layout, ctx);
        let stride = size.width as usize * layout.packed_bytes;
        let decoded = |error: Option<DecodeError>| {
            let picture = decode_rows(&self.info, shape, req.target, ctx, |y, out| {
                layout.convert(&packed.as_slice()[y as usize * stride..][..stride], out);
                Ok(())
            })?;
            match error {
                Some(DecodeError::Damaged { detail, .. }) => Err(DecodeError::Damaged {
                    detail,
                    partial: Some(Box::new(picture)),
                }),
                Some(error) => Err(error),
                None => Ok(picture),
            }
        };
        match result {
            Ok(()) => decoded(None),
            Err(e @ DecodeError::Damaged { .. }) if rows_read > 0 => decoded(Some(e)),
            Err(e) => Err(e),
        }
    }
}

impl PngReader {
    /// `None` where the crate has to do more than to unpack, and where a damaged file may still
    /// have some good rows.
    fn whole(&self, rows: &Rows, layout: Layout, ctx: &DecodeCtx) -> Option<WholeRows> {
        let header = rows.info();
        let is_plain = (header.color_type, header.bit_depth) == rows.output_color_type();
        if !ctx.limits.thumbnail || header.interlaced || !is_plain {
            return None;
        }
        let (width, height) = (header.width as usize, header.height as usize);
        let len = width.checked_mul(layout.packed_bytes)?;
        let bytes = (len as u64 + 1).checked_mul(u64::from(header.height))?;
        ctx.limits.check_output(bytes).ok()?;
        let file = input::read_whole(&*self.src, ctx).ok()?;
        WholeRows::new(&file, len, layout.packed_bytes, height)
    }
}

fn read_row(
    rows: &mut Rows,
    layout: Layout,
    out: &mut [u8],
    ctx: &DecodeCtx,
) -> Result<(), DecodeError> {
    match rows.next_row() {
        Ok(Some(row)) => layout.convert(row.data(), out),
        Ok(None) => return Err(DecodeError::damaged("rows are missing")),
        Err(e) => return Err(map_error(e, ctx)),
    }
    Ok(())
}

/// Fills `packed` with rows in the layout of the file. Each pass is spread over the pixels that
/// later passes refine, so a file that ends early gives a coarse picture. Returns the number of
/// finished rows, also after an error.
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

pub(crate) fn map_error(error: DecodingError, ctx: &DecodeCtx) -> DecodeError {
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
    use fm_core::{Cancel, Limits, MemorySource, Orientation};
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
    fn unpacking_at_once_gives_the_same_rows() {
        use ::png::Filter;

        let (width, height) = (61_u32, 37_u32);
        let (cancel, open, small) = (Cancel::new(), Limits::for_open(), Limits::for_thumbnail());
        for color in [
            ColorType::Grayscale,
            ColorType::GrayscaleAlpha,
            ColorType::Rgb,
            ColorType::Rgba,
        ] {
            for depth in [BitDepth::Eight, BitDepth::Sixteen] {
                for filter in [
                    Filter::NoFilter,
                    Filter::Sub,
                    Filter::Up,
                    Filter::Avg,
                    Filter::Paeth,
                    Filter::Adaptive,
                ] {
                    let bytes = color.samples() * if depth == BitDepth::Sixteen { 2 } else { 1 };
                    let count = (width * height) as usize * bytes;
                    let data: Vec<u8> = (0..count as u32)
                        .map(|i| ((i.wrapping_mul(2_654_435_761) >> 27) + i / 97) as u8)
                        .collect();
                    let mut file = Vec::new();
                    let mut encoder = ::png::Encoder::new(&mut file, width, height);
                    encoder.set_color(color);
                    encoder.set_depth(depth);
                    encoder.set_filter(filter);
                    let mut writer = encoder.write_header().unwrap();
                    writer.write_image_data(&data).unwrap();
                    writer.finish().unwrap();
                    let whole = {
                        let layout = Layout::new((color, depth));
                        let len = width as usize * layout.packed_bytes;
                        WholeRows::new(&file, len, layout.packed_bytes, height as usize)
                    };
                    assert!(whole.is_some(), "{color:?} {depth:?} {filter:?}");
                    let read = |limits: &Limits, file: &[u8]| {
                        let ctx = DecodeCtx::new(&cancel, limits);
                        let source = Arc::new(MemorySource::new(file.to_vec()));
                        let mut reader = Png.open(source, &ctx).unwrap();
                        reader.decode(&DecodeReq::FULL, &ctx)
                    };
                    let expected = read(&open, &file).unwrap();
                    let found = read(&small, &file).unwrap();
                    assert_eq!(
                        found.base.bytes(),
                        expected.base.bytes(),
                        "{color:?} {filter:?}"
                    );
                    // The rows in front of the damage are still there.
                    let cut = &file[..file.len() * 2 / 3];
                    let partial = |result| match result {
                        Err(DecodeError::Damaged { partial, .. }) => partial.is_some(),
                        _ => false,
                    };
                    assert_eq!(partial(read(&open, cut)), partial(read(&small, cut)));
                }
            }
        }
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

    #[test]
    fn a_missed_deadline_stops_the_decode() {
        let source = Arc::new(MemorySource::new(corpus_bytes("c.png")));
        let (cancel, mut limits) = (Cancel::new(), Limits::for_open());
        let mut reader = Png.open(source, &DecodeCtx::new(&cancel, &limits)).unwrap();
        limits.deadline = std::time::Instant::now();
        let late = reader.decode(&DecodeReq::FULL, &DecodeCtx::new(&cancel, &limits));
        assert!(matches!(late, Err(DecodeError::TimedOut)));
    }

    fn info(file: Vec<u8>) -> ImageInfo {
        let (cancel, limits) = (Cancel::new(), Limits::for_open());
        let ctx = DecodeCtx::new(&cancel, &limits);
        let reader = Png.open(Arc::new(MemorySource::new(file)), &ctx).unwrap();
        reader.info().clone()
    }

    /// Puts a chunk in front of the first chunk with the name `before`. Checksums of extra chunks
    /// have to be right.
    fn insert(file: &[u8], before: &[u8], name: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let at = file.windows(4).position(|w| w == before).unwrap() - 4;
        let mut chunk = (data.len() as u32).to_be_bytes().to_vec();
        chunk.extend(name);
        chunk.extend(data);
        let crc = chunk[4..].iter().fold(u32::MAX, |crc, byte| {
            (0..8).fold(crc ^ u32::from(*byte), |crc, _| {
                (crc >> 1) ^ if crc & 1 == 1 { 0xedb8_8320 } else { 0 }
            })
        });
        chunk.extend((!crc).to_be_bytes());
        [&file[..at], &chunk, &file[at..]].concat()
    }

    #[test]
    fn exif_may_stand_behind_the_pixels() {
        let plain = corpus_bytes("c.png");
        assert_eq!(info(plain.clone()).orientation, Orientation::Normal);
        let block = b"MM\0\x2a\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x06\0\0\0\0\0\0";
        for before in [b"IDAT", b"IEND"] {
            let file = insert(&plain, before, b"eXIf", block);
            assert_eq!(info(file).orientation, Orientation::Rotate90);
        }
    }

    #[test]
    fn gamma_and_primaries_become_a_profile() {
        let plain = corpus_bytes("c.png");
        let srgb = info(insert(&plain, b"IDAT", b"gAMA", &45455_u32.to_be_bytes()));
        assert_eq!(srgb.color, ColorInfo::Srgb);
        assert!(!srgb.color_assumed);
        let steep = info(insert(&plain, b"IDAT", b"gAMA", &55556_u32.to_be_bytes()));
        assert!(matches!(steep.color, ColorInfo::Icc { .. }));
        assert!(!steep.color_assumed);

        // White, red, green and blue of Display P3.
        let p3 = [31270, 32900, 68000, 32000, 26500, 69000, 15000, 6000_u32];
        let wide = p3.map(u32::to_be_bytes);
        let wide = info(insert(&plain, b"IDAT", b"cHRM", wide.as_flattened()));
        assert!(matches!(wide.color, ColorInfo::Icc { .. }));
    }

    #[test]
    fn a_huge_profile_is_left_out() {
        // The size of the profile alone passes the limit.
        let huge = [&b"x\0\0"[..], &vec![0; MAX_PROFILE as usize + 1000]].concat();
        let found = info(insert(&corpus_bytes("c.png"), b"IDAT", b"iCCP", &huge));
        assert_eq!(found.color, ColorInfo::Srgb);
        assert!(found.color_assumed);
    }

    #[test]
    fn a_long_picture_is_reduced_to_fit() {
        let mut file = Vec::new();
        let mut encoder = ::png::Encoder::new(&mut file, 80, 9000);
        encoder.set_color(ColorType::Rgb);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&vec![77; 80 * 9000 * 3]).unwrap();
        writer.finish().unwrap();
        let (cancel, limits) = (Cancel::new(), Limits::for_open());
        let ctx = DecodeCtx::new(&cancel, &limits);
        let mut reader = Png.open(Arc::new(MemorySource::new(file)), &ctx).unwrap();
        let small = reader
            .decode(&DecodeReq::fit(Size::new(1200, 800)), &ctx)
            .unwrap();
        assert_eq!(small.base.size(), Size::new(8, 819));
        assert_eq!(small.base.row(818)[..4], [77, 77, 77, 255]);
        let full = reader.decode(&DecodeReq::FULL, &ctx).unwrap();
        assert_eq!(full.base.size(), Size::new(80, 9000));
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
