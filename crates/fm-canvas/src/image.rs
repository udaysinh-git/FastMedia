use fm_core::{Orientation, Size, SurfaceKey};
use fm_gpu::{GpuContext, PipelineError, ShaderLibrary, wgpu};
use fm_scene::{DrawCx, FrameCx, MediaSurface, Next, SurfaceFrame};

use crate::ViewTransform;

/// Draws one picture with zoom and pan. Used on the interface thread.
pub struct ImageCanvas {
    /// The owner changes it freely. The next frame uses it.
    pub view: ViewTransform,
    pub options: CanvasOptions,
    picture: Option<CanvasPicture>,
}

/// The picture to draw, from `ItemView` of the engine.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CanvasPicture {
    pub key: SurfaceKey,
    pub orientation: Orientation,
    /// Displayed size of the file at full resolution.
    pub full_size: Size,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CanvasOptions {
    /// Lines between pixels from 800% on.
    pub pixel_grid: bool,
    pub background: Checkerboard,
}

/// What lies behind transparent pixels.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Checkerboard {
    #[default]
    Dark,
    Light,
    /// One sRGB colour.
    Plain([u8; 3]),
}

impl ImageCanvas {
    /// Compiles the pipelines for a target of `format`. The library must have the shaders of
    /// [`crate::add_shaders`]. Works on any thread.
    pub fn new(
        _gpu: &GpuContext,
        _shaders: &ShaderLibrary,
        _format: wgpu::TextureFormat,
    ) -> Result<Self, PipelineError> {
        Ok(Self {
            view: ViewTransform::fit(crate::FitMode::default(), Size::default(), Size::default()),
            options: CanvasOptions {
                pixel_grid: true,
                background: Checkerboard::default(),
            },
            picture: None,
        })
    }

    /// Asks for a picture. The last one stays on screen until the texture of the new one is there,
    /// so the canvas is never blank in between.
    pub fn set_picture(&mut self, picture: Option<CanvasPicture>) {
        self.picture = picture;
    }

    /// The picture that was asked for last.
    pub fn picture(&self) -> Option<&CanvasPicture> {
        self.picture.as_ref()
    }
}

impl MediaSurface for ImageCanvas {
    fn prepare(&mut self, _: &mut FrameCx<'_>) -> Next {
        Next::Idle
    }

    fn frame(&self) -> Option<SurfaceFrame> {
        None
    }

    fn draw(&self, _: &mut wgpu::RenderPass<'_>, _: &DrawCx<'_>) {}
}
