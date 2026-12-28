//! Frames of an animation on their way from a decode thread to the canvas.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use crate::{Size, TextureAlpha, UploadFormat};

/// One whole picture of an animation in the form in which the GPU takes it. The fields have the
/// meaning of those in [`crate::TextureDesc`].
pub struct ReadyFrame {
    /// Its place in the file, counted from 0.
    pub index: u32,
    pub size: Size,
    pub format: UploadFormat,
    pub alpha: TextureAlpha,
    pub to_working: [[f32; 3]; 3],
    /// All rows without padding.
    pub rows: Vec<u8>,
    /// How long it stays on screen. Never zero.
    pub delay: Duration,
}

impl fmt::Debug for ReadyFrame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ReadyFrame({:?}, {:?})", self.size, self.delay)
    }
}

#[derive(Clone, Debug)]
pub enum NextFrame {
    Ready(Arc<ReadyFrame>),
    /// The decoder is behind. It wakes the interface when it has one.
    Waiting,
    /// The last one stays on screen.
    End,
}

/// Gives the frames in the order in which they are shown, with every repetition.
pub trait FrameStream {
    /// Does not wait.
    fn next_frame(&mut self) -> NextFrame;
    /// Goes on with this frame, counted from 0, also after the end.
    fn seek(&mut self, _index: u32) {}
    /// How many frames the file has, as soon as that is known.
    fn count(&self) -> Option<u32> {
        None
    }
}
