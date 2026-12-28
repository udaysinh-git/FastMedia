//! Mesh renderer: metallic roughness materials under computed studio light.
//!
//! [`Renderer`] keeps the pipelines of a device and [`GpuModel`] the buffers and textures of one
//! file. Both are made on a worker thread. [`ModelSurface`] draws a model into a texture of its
//! own, which the compositor and a flight use like any picture, and only when [`Look`] has changed.

mod anim;
mod light;
mod mips;
mod model;
mod order;
mod renderer;
mod still;
mod surface;

pub use anim::Posed;
pub use light::Lighting;
pub use model::GpuModel;
pub use renderer::{RenderError, Renderer};
pub use still::{shot, still};
pub use surface::{Look, ModelSurface, Shading};

/// Adds the shaders of this crate.
pub fn add_shaders(library: &mut fm_gpu::ShaderLibrary) {
    library.add("model", include_str!("shaders/model.wgsl"));
}
