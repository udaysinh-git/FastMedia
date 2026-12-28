//! HEIC and AVIF through `heifer`, which has HEVC and AV1 decoders in Rust.

use std::io::Cursor;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use bytes::Bytes;
use fm_core::{
    Alpha, AnimInfo, ByteSource, ColorInfo, DecodeCtx, DecodeError, DecodeReq, Decoded, Decoder,
    DecoderCaps, DecoderId, FormatId, Frame, FrameReader, ImageInfo, ImageReader, PixelBuf,
    PixelFormat, Quality, Size, Target,
};
use heifer::{DecodeControl, HeifFile, Image, Options, PreviewOptions, ReadError, SequenceReader};
use heifer_isobmff::boxes::{ColorInfo as FileColor, Property};

use crate::anim::{Clock, no_checkpoints};
use crate::buffer::{rgba8, rgba16};
use crate::exif::ExifData;
use crate::rows::{decode_whole, decoded, no_regions, still};
use crate::{coded, input, profile};

/// Several pictures are decoded at the same time, so one does not take all cores.
const THREADS: usize = 4;

pub struct Heif;

impl Decoder for Heif {
    fn id(&self) -> DecoderId {
        DecoderId("heifer.heif")
    }

    fn formats(&self) -> &'static [FormatId] {
        &[FormatId::Heic, FormatId::Avif]
    }

    fn caps(&self) -> DecoderCaps {
        DecoderCaps::SCALED | DecoderCaps::PREVIEW | DecoderCaps::FRAMES
    }

    fn open(
        &self,
        src: Arc<dyn ByteSource>,
        ctx: &DecodeCtx,
    ) -> Result<Box<dyn ImageReader>, DecodeError> {
        let bytes = input::read_whole(&*src, ctx)?;
        let (info, has_still) = read_info(&bytes, ctx)?;
        Ok(Box::new(HeifReader {
            bytes,
            info,
            has_still,
        }))
    }
}

struct HeifReader {
    bytes: Bytes,
    info: ImageInfo,
    /// Otherwise there is only an animation.
    has_still: bool,
}

fn read_info(bytes: &Bytes, ctx: &DecodeCtx) -> Result<(ImageInfo, bool), DecodeError> {
    ctx.check()?;
    let header = heifer::read_info(bytes).map_err(|e| map_error(e, ctx))?;
    let size = Size::new(header.width, header.height);
    if size.is_empty() {
        return Err(DecodeError::damaged("the picture has no pixels"));
    }
    ctx.limits.check_side(size)?;
    let alpha = if header.has_alpha {
        Alpha::Straight
    } else {
        Alpha::Opaque
    };
    let format = match fm_core::sniff(&bytes[..bytes.len().min(fm_core::SNIFF_LEN)], None).format {
        FormatId::Avif => FormatId::Avif,
        _ => FormatId::Heic,
    };
    // Damage beside the pixels is no reason to refuse the picture.
    let metadata = heifer::read_metadata(bytes).unwrap_or_default();
    let color = match metadata.icc_profile {
        Some(profile) => Some(ColorInfo::icc(profile)),
        None => coded_color(bytes).or_else(|| {
            let exif = ExifData::parse(&metadata.exif?);
            exif.adobe_rgb.then(profile::adobe_rgb).flatten()
        }),
    };
    let frames = if header.has_sequence {
        let sequence = heifer::read_sequence(bytes).ok().flatten();
        sequence.map_or(1, |sequence| sequence.frames.len().max(1) as u32)
    } else {
        1
    };
    // The decoder turns the pixels itself. The orientation in EXIF does not count in these files.
    let info = ImageInfo {
        bits_per_channel: header.bit_depth,
        color_assumed: color.is_none(),
        color: color.unwrap_or(ColorInfo::Srgb),
        frames: Some(frames),
        ..still(format, size, alpha)
    };
    Ok((info, header.has_primary_image))
}

/// The colours that the file names by number.
fn coded_color(bytes: &[u8]) -> Option<ColorInfo> {
    let file = HeifFile::parse(bytes).ok()?;
    // The picture may be made of tiles, and those have the colours.
    let tile = file.referenced_items(file.primary_id, b"dimg");
    let items = [Some(file.primary_id), tile.first().copied()];
    let (primaries, transfer) = items.into_iter().flatten().find_map(|item| {
        file.item_properties(item)
            .ok()?
            .find_map(|property| match property {
                Property::Color(FileColor::Nclx {
                    primaries,
                    transfer,
                    ..
                }) => Some((*primaries, *transfer)),
                _ => None,
            })
    })?;
    // 2 means that nobody knows.
    let primaries = u8::try_from(primaries).ok().filter(|code| *code != 2)?;
    let transfer = match transfer {
        // The curves of video, which everybody shows as sRGB.
        1 | 6 | 14 | 15 | 13 => 13,
        2 => return None,
        other => u8::try_from(other).ok()?,
    };
    Some(match (primaries, transfer) {
        (1, 13) => ColorInfo::Srgb,
        (12, 13) => ColorInfo::DisplayP3,
        _ => ColorInfo::Cicp {
            primaries,
            transfer,
            matrix: 0,
            full_range: true,
        },
    })
}

fn options(ctx: &DecodeCtx) -> Options {
    Options::new()
        .with_max_threads(THREADS)
        .with_max_memory_bytes(ctx.limits.max_output_bytes)
}

/// Ends the work between two tiles when the caller gives up. Damaged tiles are left out.
fn control(ctx: &DecodeCtx) -> DecodeControl {
    let control = DecodeControl::new().with_damaged_tiles();
    let (stop, cancel, deadline) = (
        control.cancel_flag(),
        ctx.cancel.clone(),
        ctx.limits.deadline,
    );
    control.with_progress(move |_| {
        if cancel.is_cancelled() || std::time::Instant::now() >= deadline {
            stop.store(true, Ordering::Release);
        }
    })
}

impl HeifReader {
    fn whole(&self, control: &DecodeControl, ctx: &DecodeCtx) -> Result<PixelBuf, DecodeError> {
        let options = options(ctx);
        let failed = |e| map_error(e, ctx);
        let image = if !self.has_still {
            let first =
                heifer::decode_sequence_frame_with_control(&self.bytes, 0, &options, control);
            first.map_err(failed)?
        } else if self.info.bits_per_channel > 8 {
            heifer::decode_with_control(&self.bytes, &options, control).map_err(failed)?
        } else {
            let image = heifer::decode_rgba8_with_control(&self.bytes, &options, control);
            let image = image.map_err(failed)?;
            let size = Size::new(image.width, image.height);
            return rgba8(&self.info, size, &image.data);
        };
        wide(&self.info, image)
    }
}

fn wide(info: &ImageInfo, mut image: Image) -> Result<PixelBuf, DecodeError> {
    let size = Size::new(image.width, image.height);
    if image.bit_depth > 8 {
        rgba16(info, size, &mut image.data, image.bit_depth)
    } else {
        rgba8(info, size, &image.to_rgba8())
    }
}

impl ImageReader for HeifReader {
    fn info(&self) -> &ImageInfo {
        &self.info
    }

    fn preview(&mut self, _: u32, ctx: &DecodeCtx) -> Result<Option<Decoded>, DecodeError> {
        if !self.has_still {
            return Ok(None);
        }
        ctx.check()?;
        // Some cameras store it as JPEG, which the crate cannot give.
        let small = heifer::decode_thumbnail_with_options(&self.bytes, &options(ctx));
        let Ok(Some(small)) = small else {
            return Ok(None);
        };
        // It may have other colours than the picture, but no file says so in practice.
        let mut picture = decoded(wide(&self.info, small)?, &self.info, true);
        picture.quality = Quality::Preview;
        Ok(Some(picture))
    }

    fn decode(&mut self, req: &DecodeReq, ctx: &DecodeCtx) -> Result<Decoded, DecodeError> {
        ctx.check()?;
        let format = if self.info.bits_per_channel > 8 {
            PixelFormat::Rgba16
        } else {
            PixelFormat::Rgba8
        };
        if let Target::Fit { width, height } = req.target
            && ctx.limits.thumbnail
            && self.has_still
        {
            let small = coded::heif(&self.bytes, &self.info, width.max(height), ctx);
            ctx.check()?;
            if let Some(small) = small {
                return Ok(decoded(small, &self.info, true));
            }
        }
        let control = control(ctx);
        let picture = match req.target {
            Target::Region { .. } => return Err(no_regions(self.info.format)),
            // Tiles are reduced one by one, so the whole picture is never in memory.
            Target::Fit { width, height } if self.has_still && format == PixelFormat::Rgba8 => {
                let request = PreviewOptions::new(width.max(1), height.max(1))
                    .with_to_srgb(false)
                    .with_decode_options(options(ctx));
                let small =
                    heifer::decode_preview_rgba8_with_control(&self.bytes, &request, &control);
                let small = small.map_err(|e| map_error(e, ctx))?;
                let size = Size::new(small.width, small.height);
                let pixels = rgba8(&self.info, size, &small.data)?;
                decoded(pixels, &self.info, size != self.info.size)
            }
            target => {
                // The crate holds its result while it is copied.
                let bytes = format.bytes(self.info.size);
                ctx.limits.check_output(bytes.saturating_mul(2))?;
                let pixels = self.whole(&control, ctx)?;
                decode_whole(pixels, &self.info, target, ctx)?
            }
        };
        match control.damaged_tiles() {
            0 => Ok(picture),
            _ => Err(DecodeError::Damaged {
                detail: "parts of the picture are missing".into(),
                partial: Some(Box::new(picture)),
            }),
        }
    }

    fn frames(self: Box<Self>) -> Option<Box<dyn FrameReader>> {
        let sequence = heifer::read_sequence(&self.bytes).ok()??;
        // The still picture stays on screen when the animation has another shape.
        if Size::new(sequence.width, sequence.height) != self.info.size {
            return None;
        }
        let delays = { sequence.frames.iter() }
            .map(|frame| Duration::try_from_secs_f64(frame.duration).unwrap_or_default())
            .collect::<Vec<_>>();
        let frames = HeifFrames {
            anim: AnimInfo {
                size: self.info.size,
                // AVIF files that say nothing are shown for ever by browsers.
                loops: None,
                frames: u32::try_from(delays.len()).ok(),
            },
            delays,
            rows: start(&self.bytes).ok()?,
            bytes: self.bytes,
            info: self.info,
            clock: Clock::default(),
        };
        Some(Box::new(frames))
    }
}

type Frames = SequenceReader<Cursor<Bytes>>;

fn start(bytes: &Bytes) -> Result<Frames, ReadError> {
    let options = Options::new()
        .with_max_threads(THREADS)
        .with_max_memory_bytes(fm_core::Limits::for_open().max_output_bytes);
    heifer::decode_sequence_reader_with_options(Cursor::new(bytes.clone()), &options)
}

struct HeifFrames {
    bytes: Bytes,
    info: ImageInfo,
    anim: AnimInfo,
    delays: Vec<Duration>,
    rows: Frames,
    clock: Clock,
}

impl FrameReader for HeifFrames {
    fn info(&self) -> &AnimInfo {
        &self.anim
    }

    fn next(&mut self, ctx: &DecodeCtx) -> Result<Option<Frame>, DecodeError> {
        ctx.check()?;
        let Some(image) = self.rows.next() else {
            return Ok(None);
        };
        let image = image.map_err(|e| map_read_error(e, ctx))?;
        let delay = self.delays.get(self.clock.index as usize);
        let delay = delay.copied().unwrap_or_default();
        let pixels = Arc::new(wide(&self.info, image)?);
        Ok(Some(self.clock.frame(delay, pixels)))
    }

    fn rewind(&mut self) -> Result<(), DecodeError> {
        self.rows = start(&self.bytes).map_err(|e| DecodeError::damaged(e.to_string()))?;
        self.clock = Clock::default();
        Ok(())
    }

    no_checkpoints!();
}

fn map_read_error(error: ReadError, ctx: &DecodeCtx) -> DecodeError {
    match error {
        ReadError::Io(e) => e.into(),
        ReadError::Heif(e) => map_error(e, ctx),
        other => DecodeError::damaged(other.to_string()),
    }
}

fn map_error(error: heifer::Error, ctx: &DecodeCtx) -> DecodeError {
    match error {
        heifer::Error::Cancelled => ctx.check().err().unwrap_or(DecodeError::Cancelled),
        heifer::Error::Unsupported(what) => DecodeError::unsupported(FormatId::Heic, what),
        heifer::Error::LimitExceeded(_) => DecodeError::TooLarge {
            needed: ctx.limits.max_output_bytes.saturating_add(1),
            allowed: ctx.limits.max_output_bytes,
        },
        other => DecodeError::damaged(other.to_string()),
    }
}
