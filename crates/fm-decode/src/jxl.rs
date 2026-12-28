//! JPEG XL through `jxl`, the decoder of Chrome and Firefox.

use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;

use ::jxl::api::{
    AlphaMode, Endianness, Event, ExtraChannel, JxlBasicInfo, JxlBitDepth, JxlColorEncoding,
    JxlColorProfile, JxlColorType, JxlDataFormat, JxlDecoder, JxlDecoderOptions, JxlOutputBuffer,
    JxlParallelRunner, JxlParallelRunnerFun, JxlPixelFormat, JxlPrimaries, JxlTransferFunction,
    JxlWhitePoint, ProfileLevel,
};
use ::jxl::error::Error;
use bytes::Bytes;
use fm_core::{
    Alpha, AnimInfo, ByteSource, ColorInfo, DecodeCtx, DecodeError, DecodeReq, Decoded, Decoder,
    DecoderCaps, DecoderId, FormatId, Frame, FrameReader, ImageInfo, ImageReader, PixelBuf,
    PixelFormat, Size, Target,
};

use crate::anim::{Clock, no_checkpoints};
use crate::input;
use crate::rows::{cut_off, decode_whole, no_regions, spoiled, still};

const FORMAT: FormatId = FormatId::Jxl;
/// Several pictures are decoded at the same time, so one does not take all cores.
const THREADS: usize = 4;

pub struct Jxl;

impl Decoder for Jxl {
    fn id(&self) -> DecoderId {
        DecoderId("jxl.jxl")
    }

    fn formats(&self) -> &'static [FormatId] {
        &[FORMAT]
    }

    fn caps(&self) -> DecoderCaps {
        DecoderCaps::FRAMES
    }

    fn open(
        &self,
        src: Arc<dyn ByteSource>,
        ctx: &DecodeCtx,
    ) -> Result<Box<dyn ImageReader>, DecodeError> {
        let bytes = input::read_whole(&*src, ctx)?;
        let (_, info, _) = Session::start(&bytes, ctx)?;
        Ok(Box::new(JxlReader { bytes, info }))
    }
}

struct JxlReader {
    bytes: Bytes,
    info: ImageInfo,
}

/// One pass through the file.
struct Session {
    decoder: JxlDecoder,
    rest: Bytes,
    format: PixelFormat,
}

struct Loops(Option<u32>);

impl Session {
    /// Reads everything in front of the first frame.
    fn start(bytes: &Bytes, ctx: &DecodeCtx) -> Result<(Self, ImageInfo, Loops), DecodeError> {
        let mut options = JxlDecoderOptions::default();
        options.alpha_mode = AlphaMode::Unpremultiplied;
        options.max_profile_level = ProfileLevel::Main10;
        let samples = ctx.limits.max_output_bytes / 4;
        options.sample_limit = Some(usize::try_from(samples).unwrap_or(usize::MAX));
        let mut session = Self {
            decoder: JxlDecoder::new(options),
            rest: bytes.clone(),
            format: PixelFormat::Rgba8,
        };
        while session.step(None, ctx)? != Event::BasicInfo {}
        let header = session.decoder.basic_info().ok_or_else(cut_off)?;
        let side = |side: usize| u32::try_from(side).unwrap_or(u32::MAX);
        let size = Size::new(side(header.size.0), side(header.size.1));
        if size.is_empty() {
            return Err(DecodeError::damaged("the picture has no pixels"));
        }
        ctx.limits.check_side(size)?;
        let loops = header.animation.as_ref().map(|a| a.num_loops);
        let is_animated = loops.is_some();
        let alpha = if has_alpha(header) {
            Alpha::Straight
        } else {
            Alpha::Opaque
        };

        let bits = header.bit_depth.bits_per_sample().min(32) as u8;
        let native = Endianness::native();
        let (format, samples) = match header.bit_depth {
            JxlBitDepth::Float { .. } => (
                PixelFormat::Rgba16F,
                JxlDataFormat::F16 { endianness: native },
            ),
            JxlBitDepth::Int { .. } if bits > 8 => (
                PixelFormat::Rgba16,
                JxlDataFormat::U16 {
                    endianness: native,
                    bit_depth: 16,
                },
            ),
            JxlBitDepth::Int { .. } => (PixelFormat::Rgba8, JxlDataFormat::U8 { bit_depth: 8 }),
        };
        let layout = JxlPixelFormat {
            color_type: JxlColorType::Rgba,
            color_data_format: Some(samples),
            extra_channel_format: vec![None; header.extra_channels.len()],
        };
        let set = session.decoder.set_pixel_format(layout);
        set.map_err(|e| map_error(e, ctx))?;
        session.format = format;
        let profile = session.decoder.output_color_profile();
        let info = ImageInfo {
            bits_per_channel: bits,
            color: profile.and_then(color).unwrap_or(ColorInfo::Srgb),
            color_assumed: false,
            // The number stands nowhere.
            frames: (!is_animated).then_some(1),
            ..still(FORMAT, size, alpha)
        };
        Ok((session, info, Loops(loops.filter(|loops| *loops > 0))))
    }

    fn step(
        &mut self,
        buffers: Option<&mut [JxlOutputBuffer]>,
        ctx: &DecodeCtx,
    ) -> Result<Event, DecodeError> {
        ctx.check()?;
        let mut input: &[u8] = &self.rest;
        let before = input.len();
        let mut runner = Runner(ctx);
        let event = self.decoder.process(&mut input, buffers, Some(&mut runner));
        let used = before - input.len();
        self.rest = self.rest.slice(used..);
        match event.map_err(|e| map_error(e, ctx))? {
            Event::NeedMoreInput { .. } if used == 0 || self.rest.is_empty() => Err(cut_off()),
            event => Ok(event),
        }
    }

    /// The next frame and how long it is shown. `None` after the last one.
    fn frame(
        &mut self,
        info: &ImageInfo,
        ctx: &DecodeCtx,
    ) -> Result<Option<(PixelBuf, Duration)>, DecodeError> {
        // The decoder works with floats, in bands of the picture.
        let bytes = self.format.bytes(info.size);
        ctx.limits.check_output(bytes.saturating_mul(2))?;
        let mut pixels = PixelBuf::new(self.format, info.size, info.alpha)?;
        pixels.color = info.color.clone();
        pixels.color_assumed = info.color_assumed;
        let (rows, stride) = (info.size.height as usize, pixels.stride as usize);
        let mut delay = Duration::ZERO;
        let result = loop {
            let mut buffers = [JxlOutputBuffer::new(pixels.bytes_mut(), rows, stride)];
            match self.step(Some(&mut buffers), ctx) {
                Ok(Event::FrameHeader) => {
                    let header = self.decoder.frame_header();
                    let millis = header.and_then(|header| header.duration).unwrap_or(0.0);
                    delay = Duration::try_from_secs_f64(millis / 1000.0).unwrap_or_default();
                }
                Ok(Event::FrameComplete { .. }) => break Ok(()),
                Ok(Event::Complete) => return Ok(None),
                Ok(_) => {}
                Err(error) => {
                    // A file that is not there completely has a coarse picture early.
                    let mut runner = Runner(ctx);
                    let is_cut = matches!(error, DecodeError::Damaged { .. });
                    let shown = is_cut
                        && self
                            .decoder
                            .flush_pixels(&mut buffers, Some(&mut runner))
                            .unwrap_or(false);
                    break if shown { Err(error) } else { return Err(error) };
                }
            }
        };
        match result {
            Ok(()) => Ok(Some((pixels, delay))),
            Err(DecodeError::Damaged { detail, .. }) => Err(DecodeError::Damaged {
                detail,
                partial: Some(Box::new(crate::rows::decoded(pixels, info, false))),
            }),
            Err(error) => Err(error),
        }
    }
}

fn has_alpha(header: &JxlBasicInfo) -> bool {
    let mut channels = header.extra_channels.iter();
    channels.any(|channel| channel.ec_type == ExtraChannel::Alpha)
}

fn color(profile: &JxlColorProfile) -> Option<ColorInfo> {
    let icc = || Some(ColorInfo::icc(profile.try_as_icc()?.into_owned()));
    let JxlColorProfile::Simple(encoding) = profile else {
        return icc();
    };
    // Gray arrives in three equal channels, so the primaries do not matter.
    let (primaries, white, curve) = match encoding {
        JxlColorEncoding::RgbColorSpace {
            white_point,
            primaries,
            transfer_function,
            ..
        } => (primaries, white_point, transfer_function),
        JxlColorEncoding::GrayscaleColorSpace {
            transfer_function, ..
        } => (&JxlPrimaries::SRGB, &JxlWhitePoint::D65, transfer_function),
        JxlColorEncoding::XYB { .. } => return None,
    };
    let primaries = match (primaries, white) {
        (JxlPrimaries::SRGB, JxlWhitePoint::D65) => 1,
        (JxlPrimaries::BT2100, JxlWhitePoint::D65) => 9,
        (JxlPrimaries::P3, JxlWhitePoint::D65) => 12,
        _ => return icc(),
    };
    let transfer = match curve {
        JxlTransferFunction::BT709 => 1,
        JxlTransferFunction::Linear => 8,
        JxlTransferFunction::SRGB => 13,
        JxlTransferFunction::PQ => 16,
        JxlTransferFunction::HLG => 18,
        JxlTransferFunction::DCI | JxlTransferFunction::Gamma(_) => return icc(),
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

/// Gives the parts of a picture to a few threads and stops when the caller gives up.
struct Runner<'a>(&'a DecodeCtx<'a>);

impl JxlParallelRunner for Runner<'_> {
    fn run(&mut self, num: usize, fun: &JxlParallelRunnerFun<'_>) -> Result<(), Error> {
        let (cancel, deadline) = (self.0.cancel, self.0.limits.deadline);
        let part = |i| {
            if cancel.is_cancelled() || std::time::Instant::now() >= deadline {
                return Err(Error::ApiUsageError("stopped"));
            }
            fun(i)
        };
        let failed = Mutex::new(Ok(()));
        let next = std::sync::atomic::AtomicUsize::new(0);
        let work = || {
            loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if i >= num {
                    break;
                }
                if let Err(error) = part(i) {
                    *failed.lock().unwrap_or_else(|e| e.into_inner()) = Err(error);
                    break;
                }
            }
        };
        std::thread::scope(|scope| {
            for _ in 1..num.min(THREADS) {
                scope.spawn(work);
            }
            work();
        });
        failed.into_inner().unwrap_or_else(|e| e.into_inner())
    }

    fn num_threads(&self) -> usize {
        THREADS
    }
}

impl ImageReader for JxlReader {
    fn info(&self) -> &ImageInfo {
        &self.info
    }

    fn preview(&mut self, _: u32, _: &DecodeCtx) -> Result<Option<Decoded>, DecodeError> {
        Ok(None)
    }

    fn decode(&mut self, req: &DecodeReq, ctx: &DecodeCtx) -> Result<Decoded, DecodeError> {
        if let Target::Region { .. } = req.target {
            return Err(no_regions(FORMAT));
        }
        let (mut session, info, _) = Session::start(&self.bytes, ctx)?;
        let (pixels, _) = session.frame(&info, ctx)?.ok_or_else(cut_off)?;
        decode_whole(pixels, &info, req.target, ctx)
    }

    fn frames(self: Box<Self>) -> Option<Box<dyn FrameReader>> {
        let limits = fm_core::Limits::for_open();
        let cancel = fm_core::Cancel::new();
        let ctx = DecodeCtx::new(&cancel, &limits);
        let (session, info, Loops(loops)) = Session::start(&self.bytes, &ctx).ok()?;
        if info.frames == Some(1) {
            return None;
        }
        Some(Box::new(JxlFrames {
            anim: AnimInfo {
                size: info.size,
                loops,
                frames: None,
            },
            session,
            bytes: self.bytes,
            info,
            clock: Clock::default(),
        }))
    }
}

struct JxlFrames {
    bytes: Bytes,
    info: ImageInfo,
    anim: AnimInfo,
    session: Session,
    clock: Clock,
}

impl FrameReader for JxlFrames {
    fn info(&self) -> &AnimInfo {
        &self.anim
    }

    fn next(&mut self, ctx: &DecodeCtx) -> Result<Option<Frame>, DecodeError> {
        let Some((pixels, delay)) = self.session.frame(&self.info, ctx)? else {
            return Ok(None);
        };
        Ok(Some(self.clock.frame(delay, Arc::new(pixels))))
    }

    fn rewind(&mut self) -> Result<(), DecodeError> {
        let limits = fm_core::Limits::for_open();
        let cancel = fm_core::Cancel::new();
        let start = Session::start(&self.bytes, &DecodeCtx::new(&cancel, &limits));
        self.session = start?.0;
        self.clock = Clock::default();
        Ok(())
    }

    no_checkpoints!();
}

fn map_error(error: Error, ctx: &DecodeCtx) -> DecodeError {
    if let Err(stopped) = ctx.check() {
        return stopped;
    }
    match error {
        Error::OutOfBounds(_) => cut_off(),
        Error::ImageSizeTooLarge(..) | Error::ImageDimensionTooLarge(_) => DecodeError::TooLarge {
            needed: ctx.limits.max_output_bytes.saturating_add(1),
            allowed: ctx.limits.max_output_bytes,
        },
        Error::SectionTooShort => cut_off(),
        other => spoiled(other),
    }
}
