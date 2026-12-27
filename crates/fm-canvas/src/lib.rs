//! Image canvas, tiles, compare and panorama.

mod image;
mod transform;

pub use image::{CanvasOptions, CanvasPicture, Checkerboard, ImageCanvas};
pub use transform::{FitMode, ViewTransform};

/// Adds the shaders of this crate. Call it once per library, before [`ImageCanvas::new`].
pub fn add_shaders(_library: &mut fm_gpu::ShaderLibrary) {}
