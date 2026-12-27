//! Image canvas, tiles, compare and panorama.

mod anim;
mod image;
mod place;
mod transform;

pub use anim::FramePlayer;
/// The type of the points in [`ViewTransform`].
pub use glam::DVec2;
pub use image::{CanvasOptions, CanvasPicture, Checkerboard, Enlarge, ImageCanvas};
pub use transform::{FitMode, MAX_ZOOM, MIN_ZOOM, ViewTransform, step_zoom};

/// Adds the shaders of this crate. Call it once per library, before [`ImageCanvas::new`].
pub fn add_shaders(library: &mut fm_gpu::ShaderLibrary) {
    library.add("image", include_str!("shaders/image.wgsl"));
}
