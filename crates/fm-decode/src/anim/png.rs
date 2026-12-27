use std::io::Cursor;
use std::sync::Arc;
use std::time::Duration;

use ::png::{BlendOp, DisposeOp, Limits, Reader, Transformations};
use bytes::Bytes;
use fm_core::{AnimInfo, DecodeCtx, DecodeError, Frame, FrameReader, ImageInfo, PixelFormat, Rect};

use super::canvas::{Canvas, Dispose, over};
use super::{Clock, no_checkpoints};
use crate::linear::zeroed;
use crate::png::map_error;

pub struct PngFrames {
    bytes: Bytes,
    info: ImageInfo,
    anim: AnimInfo,
    rows: Reader<Cursor<Bytes>>,
    canvas: Canvas,
    /// One frame in the layout of the crate.
    packed: Vec<u8>,
    clock: Clock,
}

impl PngFrames {
    /// `None` for a still picture.
    pub fn new(
        bytes: Bytes,
        info: ImageInfo,
        ctx: &DecodeCtx,
    ) -> Result<Option<Self>, DecodeError> {
        let rows = start(&bytes, ctx)?;
        let Some(control) = rows.info().animation_control else {
            return Ok(None);
        };
        ctx.limits
            .check_output(PixelFormat::Rgba8.bytes(info.size).saturating_mul(4))?;
        Ok(Some(Self {
            anim: AnimInfo {
                size: info.size,
                loops: Some(control.num_plays).filter(|plays| *plays > 0),
                frames: Some(control.num_frames),
            },
            packed: zeroed(rows.output_buffer_size().unwrap_or(0))?,
            canvas: Canvas::new(info.size)?,
            clock: Clock::default(),
            rows,
            bytes,
            info,
        }))
    }
}

fn start(bytes: &Bytes, ctx: &DecodeCtx) -> Result<Reader<Cursor<Bytes>>, DecodeError> {
    let limits = Limits {
        bytes: usize::try_from(ctx.limits.max_output_bytes).unwrap_or(usize::MAX),
    };
    let mut decoder = ::png::Decoder::new_with_limits(Cursor::new(bytes.clone()), limits);
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    decoder.set_transformations(Transformations::EXPAND | Transformations::STRIP_16);
    decoder.read_info().map_err(|e| map_error(e, ctx))
}

impl FrameReader for PngFrames {
    fn info(&self) -> &AnimInfo {
        &self.anim
    }

    fn next(&mut self, ctx: &DecodeCtx) -> Result<Option<Frame>, DecodeError> {
        ctx.check()?;
        if Some(self.clock.index) == self.anim.frames {
            return Ok(None);
        }
        let known = self.rows.info().frame_control;
        // The picture for old programs has no control block and is no part of the animation.
        let control = match known.filter(|_| self.clock.index == 0) {
            Some(control) => control,
            None => *self.rows.next_frame_info().map_err(|e| map_error(e, ctx))?,
        };
        let found = self.rows.next_frame(&mut self.packed);
        let found = found.map_err(|e| map_error(e, ctx))?;
        let area = Rect {
            x: control.x_offset,
            y: control.y_offset,
            width: control.width,
            height: control.height,
        };
        let dispose = match control.dispose_op {
            DisposeOp::None => Dispose::Keep,
            DisposeOp::Background => Dispose::Clear,
            // There is nothing before the first one.
            DisposeOp::Previous if self.clock.index == 0 => Dispose::Clear,
            DisposeOp::Previous => Dispose::Restore,
        };
        self.canvas.begin(area, dispose)?;
        let samples = found.color_type.samples();
        for (y, line) in (0..area.height).zip(self.packed.chunks_exact(found.line_size)) {
            for (out, from) in { self.canvas.row(area, y).iter_mut() }.zip(line.chunks(samples)) {
                let pixel = match *from {
                    [v] => [v, v, v, 255],
                    [v, a] => [v, v, v, a],
                    [r, g, b] => [r, g, b, 255],
                    [r, g, b, a] => [r, g, b, a],
                    _ => [0; 4],
                };
                match control.blend_op {
                    BlendOp::Source => *out = pixel,
                    BlendOp::Over => over(out, pixel),
                }
            }
        }
        let parts = match control.delay_den {
            0 => 100,
            parts => u32::from(parts),
        };
        let delay = Duration::from_secs(control.delay_num.into()) / parts;
        let pixels = Arc::new(self.canvas.picture(&self.info)?);
        Ok(Some(self.clock.frame(delay, pixels)))
    }

    fn rewind(&mut self) -> Result<(), DecodeError> {
        let (cancel, limits) = (fm_core::Cancel::new(), fm_core::Limits::for_open());
        self.rows = start(&self.bytes, &DecodeCtx::new(&cancel, &limits))?;
        self.canvas.clear();
        self.clock = Clock::default();
        Ok(())
    }

    no_checkpoints!();
}
