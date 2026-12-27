use std::io::Cursor;
use std::num::NonZeroU64;
use std::sync::Arc;
use std::time::Duration;

use ::gif::{ColorOutput, DecodeOptions, DisposalMethod, MemoryLimit, Repeat};
use bytes::Bytes;
use fm_core::{AnimInfo, DecodeCtx, DecodeError, Frame, FrameReader, ImageInfo, Rect};

use super::canvas::{Canvas, Dispose};
use super::{Clock, no_checkpoints};
use crate::gif::{map_error, row_order};
use crate::linear::zeroed;

pub struct GifFrames {
    bytes: Bytes,
    info: ImageInfo,
    anim: AnimInfo,
    decoder: ::gif::Decoder<Cursor<Bytes>>,
    canvas: Canvas,
    clock: Clock,
}

impl GifFrames {
    pub fn new(bytes: Bytes, info: ImageInfo) -> Result<Self, DecodeError> {
        Ok(Self {
            decoder: start(&bytes)?,
            canvas: Canvas::new(info.size)?,
            anim: AnimInfo {
                size: info.size,
                loops: Some(1),
                frames: None,
            },
            clock: Clock::default(),
            bytes,
            info,
        })
    }
}

fn start(bytes: &Bytes) -> Result<::gif::Decoder<Cursor<Bytes>>, DecodeError> {
    let mut options = DecodeOptions::new();
    options.set_color_output(ColorOutput::Indexed);
    let metadata = NonZeroU64::MIN.saturating_add(64 << 20);
    options.set_memory_limit(MemoryLimit::Bytes(metadata));
    options
        .read_info(Cursor::new(bytes.clone()))
        .map_err(map_error)
}

impl FrameReader for GifFrames {
    fn info(&self) -> &AnimInfo {
        &self.anim
    }

    fn next(&mut self, ctx: &DecodeCtx) -> Result<Option<Frame>, DecodeError> {
        ctx.check()?;
        let Some(frame) = self.decoder.next_frame_info().map_err(map_error)? else {
            return Ok(None);
        };
        let area = Rect {
            x: frame.left.into(),
            y: frame.top.into(),
            width: frame.width.into(),
            height: frame.height.into(),
        };
        let (interlaced, transparent) = (frame.interlaced, frame.transparent);
        let delay = Duration::from_millis(u64::from(frame.delay) * 10);
        let dispose = match frame.dispose {
            DisposalMethod::Any | DisposalMethod::Keep => Dispose::Keep,
            DisposalMethod::Background => Dispose::Clear,
            DisposalMethod::Previous => Dispose::Restore,
        };
        // The block with the number stands in front of the first frame. It counts what follows
        // the first time.
        self.anim.loops = match self.decoder.repeat() {
            Repeat::Infinite => None,
            Repeat::Finite(more) => Some(u32::from(more) + 1),
        };
        let mut colors = [[0, 0, 0, 255]; 256];
        let stored = self.decoder.palette().map_err(map_error)?;
        for (color, [r, g, b]) in colors.iter_mut().zip(stored.as_chunks().0) {
            *color = [*r, *g, *b, 255];
        }

        self.canvas.begin(area, dispose)?;
        let mut row = zeroed::<u8>(area.width as usize)?;
        let rows = if area.width == 0 { 0 } else { area.height };
        for y in row_order(rows, interlaced) {
            ctx.check()?;
            if !self.decoder.fill_buffer(&mut row).map_err(map_error)? {
                return Err(crate::rows::cut_off());
            }
            for (out, index) in self.canvas.row(area, y).iter_mut().zip(&row) {
                if Some(*index) != transparent {
                    *out = colors[usize::from(*index)];
                }
            }
        }
        let pixels = Arc::new(self.canvas.picture(&self.info)?);
        Ok(Some(self.clock.frame(delay, pixels)))
    }

    fn rewind(&mut self) -> Result<(), DecodeError> {
        self.decoder = start(&self.bytes)?;
        self.canvas.clear();
        self.clock = Clock::default();
        Ok(())
    }

    no_checkpoints!();
}
