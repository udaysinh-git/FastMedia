use fm_gpu::{DisplayTransform, GpuContext, PipelineError, Rect, ShaderLibrary, wgpu};

use crate::{MediaQuad, MediaSurface};

/// The window sized textures that egui paints into, and the final pass. One per window, used on
/// the interface thread, dropped after a device loss.
pub struct Compositor {
    size: [u32; 2],
}

/// Both layers are [`Compositor::LAYER_FORMAT`] and hold sRGB encoded, premultiplied values.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Layer {
    /// Opaque. Cell plates and thumbnails are drawn first, so egui paints with `LoadOp::Load`.
    Browser,
    /// Everything above the media. egui clears it to transparent.
    Chrome,
}

/// Contents of the final pass, from back to front in the order of the fields.
pub struct Scene<'a> {
    /// sRGB colour behind the media.
    pub canvas: [u8; 3],
    /// Draw the browser layer.
    pub browser: bool,
    /// 0 to 1, how much of the canvas colour covers the browser during a flight.
    pub scrim: f32,
    pub media: Media<'a>,
    /// Draw the chrome layer. False when nothing of it is visible.
    pub chrome: bool,
}

pub enum Media<'a> {
    None,
    /// One surface, or two to four compare panes.
    /// `prepare` has been called on each in this frame.
    Surfaces(&'a [Pane<'a>]),
    /// A picture on its way between the browser and the viewer.
    Flight(&'a MediaQuad),
}

/// A surface at its place in the window.
#[derive(Clone, Copy)]
pub struct Pane<'a> {
    /// Physical pixels of the window.
    pub area: Rect,
    pub surface: &'a dyn MediaSurface,
}

impl Compositor {
    pub const LAYER_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

    /// `format` is that of the swapchain, see `WindowSurface::format`. The library must have the
    /// shaders of [`crate::add_shaders`]. Works on any thread.
    pub fn new(
        _gpu: &GpuContext,
        _shaders: &ShaderLibrary,
        _format: wgpu::TextureFormat,
    ) -> Result<Self, PipelineError> {
        Ok(Self { size: [0; 2] })
    }

    /// Size of the window in physical pixels. Returns true when the layers have lost their contents
    /// and have to be painted again.
    pub fn resize(&mut self, _gpu: &GpuContext, size: [u32; 2]) -> bool {
        std::mem::replace(&mut self.size, size) != size
    }

    /// The target for egui. Makes the texture when it does not exist, with undefined contents.
    /// `None` while the window has no area.
    pub fn layer(&mut self, _gpu: &GpuContext, _layer: Layer) -> Option<wgpu::TextureView> {
        None
    }

    /// Frees the texture of a layer that has not been visible for 5 seconds.
    pub fn release(&mut self, _layer: Layer) {}

    /// Records the final pass into `target`, which it clears. A layer without a texture is left
    /// out. The caller submits the encoder and presents.
    pub fn render(
        &mut self,
        _gpu: &GpuContext,
        _encoder: &mut wgpu::CommandEncoder,
        _target: &wgpu::TextureView,
        _display: &DisplayTransform,
        _scene: &Scene<'_>,
    ) {
    }
}
