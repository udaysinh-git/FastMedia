use std::io::Cursor;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use fm_core::{
    Alpha, AnimInfo, DecodeCtx, DecodeError, Frame, FrameReader, ImageInfo, PixelBuf, PixelFormat,
};
use image_webp::{LoopCount, WebPDecoder};

use super::{Clock, no_checkpoints};
use crate::webp::{expand, map_error};

pub struct WebPFrames {
    info: ImageInfo,
    anim: AnimInfo,
    /// It puts the frames together by itself.
    decoder: WebPDecoder<Cursor<Bytes>>,
    clock: Clock,
}

impl WebPFrames {
    /// `None` for a still picture.
    pub fn new(
        bytes: Bytes,
        info: ImageInfo,
        ctx: &DecodeCtx,
    ) -> Result<Option<Self>, DecodeError> {
        let mut decoder = WebPDecoder::new(Cursor::new(bytes)).map_err(|e| map_error(e, ctx))?;
        if !decoder.is_animated() {
            return Ok(None);
        }
        // The canvas and the frame of the crate, and ours.
        ctx.limits
            .check_output(PixelFormat::Rgba8.bytes(info.size).saturating_mul(4))?;
        // As browsers do it, whatever the file asks for.
        if decoder.background_color_hint().is_some() {
            decoder
                .set_background_color([0; 4])
                .map_err(|e| map_error(e, ctx))?;
        }
        Ok(Some(Self {
            anim: AnimInfo {
                size: info.size,
                loops: match decoder.loop_count() {
                    LoopCount::Forever => None,
                    LoopCount::Times(times) => Some(times.get().into()),
                },
                frames: Some(decoder.num_frames()),
            },
            clock: Clock::default(),
            decoder,
            info,
        }))
    }
}

impl FrameReader for WebPFrames {
    fn info(&self) -> &AnimInfo {
        &self.anim
    }

    fn next(&mut self, ctx: &DecodeCtx) -> Result<Option<Frame>, DecodeError> {
        ctx.check()?;
        if Some(self.clock.index) == self.anim.frames {
            return Ok(None);
        }
        let mut pixels = PixelBuf::new(PixelFormat::Rgba8, self.info.size, self.info.alpha)?;
        pixels.color = self.info.color.clone();
        pixels.color_assumed = self.info.color_assumed;
        let len = self.decoder.output_buffer_size().unwrap_or(usize::MAX);
        let out = pixels.bytes_mut().get_mut(..len);
        let out = out.ok_or_else(|| DecodeError::damaged("the size of the frames is wrong"))?;
        let delay = self.decoder.read_frame(out);
        let delay = delay.map_err(|e| map_error(e, ctx))?;
        if self.info.alpha == Alpha::Opaque {
            expand(&mut pixels)?;
        }
        let delay = Duration::from_millis(delay.into());
        Ok(Some(self.clock.frame(delay, Arc::new(pixels))))
    }

    fn rewind(&mut self) -> Result<(), DecodeError> {
        self.decoder.reset_animation();
        self.clock = Clock::default();
        Ok(())
    }

    no_checkpoints!();
}
