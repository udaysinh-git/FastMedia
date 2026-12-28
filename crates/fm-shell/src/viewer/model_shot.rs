//! Pictures of a model, drawn once more at their own size.

use std::io;
use std::sync::Arc;

use fm_3d::{GpuModel, shot};
use fm_core::PixelBuf;
use fm_engine::encode_png;
use fm_gpu::{GpuContext, Rect};

use super::model::Seen;
use crate::state::WindowState;

/// The longer side of a picture in 4K.
const LONG_SIDE: f32 = 3840.0;

/// What is on screen now, to be drawn on another thread.
pub(crate) struct Shot {
    /// Of the file, without its extension.
    pub name: String,
    gpu: GpuContext,
    model: Arc<GpuModel>,
    seen: Seen,
    size: [u32; 2],
    background: Option<[u8; 3]>,
}

/// `None` while no model is on screen.
pub(crate) fn take(window: &WindowState, viewport: Rect) -> Option<Shot> {
    let models = &window.viewer.model;
    let (gpu, model, seen, canvas) = models.stage()?.shot()?;
    let settings = &window.settings;
    let is_large = settings.text("model.shot_size") == "4k";
    Some(Shot {
        name: models.name(),
        gpu,
        model,
        seen,
        size: size(viewport, is_large),
        background: settings.is_on("model.shot_background").then_some(canvas),
    })
}

/// The proportions stay those of the window.
fn size(viewport: Rect, is_large: bool) -> [u32; 2] {
    let sides = [viewport.width, viewport.height].map(|side| side.max(1.0));
    let factor = if is_large {
        LONG_SIDE / sides[0].max(sides[1])
    } else {
        1.0
    };
    sides.map(|side| (side * factor).round().max(1.0) as u32)
}

impl Shot {
    /// Waits for the GPU.
    pub fn pixels(&self) -> io::Result<PixelBuf> {
        let drawn = shot(
            &self.gpu,
            &self.model,
            self.seen.clone(),
            self.size,
            self.background,
        );
        let drawn = drawn.map_err(io::Error::other)?;
        drawn.ok_or_else(|| io::Error::other("nothing of the model is in view"))
    }

    pub fn png(&self) -> io::Result<Vec<u8>> {
        encode_png(&self.pixels()?).map_err(io::Error::other)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_large_picture_keeps_the_proportions() {
        let window = Rect::new(0.0, 32.0, 1200.0, 768.0);
        assert_eq!(size(window, false), [1200, 768]);
        assert_eq!(size(window, true), [3840, 2458]);
    }
}
