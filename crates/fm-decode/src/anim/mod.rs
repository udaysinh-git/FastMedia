//! Animated pictures: the frames of each format, and the thread that decodes them ahead of time.

mod canvas;
mod gif;
mod play;
mod png;
mod webp;

use std::sync::Arc;
use std::time::Duration;

use fm_core::{Frame, PixelBuf};

pub use gif::GifFrames;
pub use play::Animation;
pub use png::PngFrames;
pub use webp::WebPFrames;

/// All readers start again from the beginning, which the frames in memory make rare.
macro_rules! no_checkpoints {
    () => {
        fn checkpoint(&self) -> Option<fm_core::Checkpoint> {
            None
        }

        fn restore(&mut self, _: &fm_core::Checkpoint) -> Result<(), DecodeError> {
            self.rewind()
        }
    };
}
pub(crate) use no_checkpoints;

/// Counts the frames and their times.
#[derive(Debug, Default)]
pub struct Clock {
    pub index: u32,
    start: Duration,
}

impl Clock {
    /// Files with no delay, or a very short one, were made for programs that could not keep it.
    /// Browsers show such frames for a tenth of a second.
    pub fn frame(&mut self, delay: Duration, pixels: Arc<PixelBuf>) -> Frame {
        let delay = if delay <= Duration::from_millis(10) {
            Duration::from_millis(100)
        } else {
            delay
        };
        let frame = Frame {
            index: self.index,
            start: self.start,
            delay,
            pixels,
        };
        self.index += 1;
        self.start += delay;
        frame
    }
}
