//! Gaussian splat renderer.
//!
//! [`load`] reads a file on a worker thread and copies its splats to textures part by part.
//! [`Splats`] has a thread of its own that sorts them from back to front for the last view that was
//! asked for, and a frame draws with the newest order there is. [`SplatSurface`] draws them into a
//! texture of its own, which the compositor and a flight use like any picture.

mod gpu;
mod load;
mod renderer;
mod sort;
mod still;
mod surface;

pub use fm_3d::RenderError;
pub use gpu::{Progress, Splats, Wake};
pub use load::load;
pub use renderer::Renderer;
pub use still::{first_look, shot, still};
pub use surface::{Look, SplatSurface};

/// Adds the shaders of this crate.
pub fn add_shaders(library: &mut fm_gpu::ShaderLibrary) {
    library.add("splat", include_str!("shaders/splat.wgsl"));
}
