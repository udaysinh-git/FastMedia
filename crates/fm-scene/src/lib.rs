//! Frame passes, media quads, layers, thumbnails and waveform drawing.
//!
//! A frame uses one command encoder and one submit, in the order of 02 section 3: uploads
//! (`TexturePool::record`), [`MediaSurface::prepare`], the layers that egui paints into
//! [`Compositor::layer`], then [`Compositor::render`] with the only pass into the swapchain.

mod compositor;
mod quad;
mod surface;
mod thumbs;

pub use compositor::{Compositor, Layer, Media, Pane, Scene};
pub use quad::{AdjustId, Filter, MediaQuad, RoundedClip};
pub use surface::{
    DrawCx, EyeLayout, FrameCx, FrameLease, GainMapRef, MediaSurface, Next, SourceEncoding,
    SurfaceFrame, SurfaceStore,
};
pub use thumbs::{ThumbDraw, ThumbFit, ThumbPainter, ThumbQuad, thumb_rect};

/// Adds the shaders of this crate. Call it once per library, before [`Compositor::new`].
pub fn add_shaders(library: &mut fm_gpu::ShaderLibrary) {
    library.add("layer", include_str!("shaders/layer.wgsl"));
    library.add("media", include_str!("shaders/media.wgsl"));
    library.add("thumb", include_str!("shaders/thumb.wgsl"));
}
