use std::any::Any;
use std::sync::Arc;
use std::time::Instant;

use fm_core::{GainMapParams, SurfaceKey, TextureAlpha};
use fm_gpu::{DisplayTransform, GpuContext, Mat3, Rect, TexturePool, wgpu};

/// A drawable picture. Cheap to clone. Keeps its texture alive, so an eviction cannot blank a
/// picture that is on screen or in a flight.
#[derive(Clone)]
pub struct SurfaceFrame {
    pub view: wgpu::TextureView,
    /// Stored size in texels, before the orientation is applied.
    pub size: [u32; 2],
    pub encoding: SourceEncoding,
    /// Linear light in the primaries of the source to linear Rec.2020, column by column.
    pub to_working: Mat3,
    pub alpha: TextureAlpha,
    pub gain_map: Option<GainMapRef>,
    pub eyes: EyeLayout,
    /// Changes when the pixels change.
    pub revision: u64,
    /// The device the texture belongs to, see [`GpuContext::generation`]. A frame of another
    /// generation is not drawn.
    pub generation: u64,
    /// Whatever has to live as long as the picture, such as the slot of a video frame.
    pub lease: Option<Arc<FrameLease>>,
}

/// Dropped on any thread with the last clone of the frame.
pub type FrameLease = dyn Any + Send + Sync;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SourceEncoding {
    /// A texture format with the `Srgb` suffix: the sampler returns linear light.
    SrgbHardware,
    /// `Rgba16Float`, 1.0 is SDR white.
    Linear,
    /// The same with light above SDR white.
    LinearHdr,
    /// The shader has to undo the sRGB curve.
    SrgbInShader,
    Pq {
        reference_white_nits: f32,
        peak_nits: f32,
    },
}

#[derive(Clone)]
pub struct GainMapRef {
    pub view: wgpu::TextureView,
    pub params: GainMapParams,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum EyeLayout {
    #[default]
    Mono,
    SideBySide,
    TopBottom,
    TwoLayers,
}

/// Finds textures by the key that the engine names in `ItemView::surface`.
///
/// Used on the interface thread. Tests put a map in its place.
pub trait SurfaceStore {
    /// `None` while the texture is on its way or after it was evicted. Then the caller goes on
    /// drawing the frame it already holds.
    fn frame(&self, key: &SurfaceKey) -> Option<SurfaceFrame>;
}

impl SurfaceStore for TexturePool {
    fn frame(&self, key: &SurfaceKey) -> Option<SurfaceFrame> {
        let found = self.texture(key)?;
        let encoding = if found.view.texture().format().is_srgb() {
            SourceEncoding::SrgbHardware
        } else if found.is_hdr {
            SourceEncoding::LinearHdr
        } else {
            SourceEncoding::Linear
        };
        Some(SurfaceFrame {
            view: found.view,
            size: found.size,
            encoding,
            to_working: found.to_working,
            alpha: found.alpha,
            gain_map: None,
            eyes: EyeLayout::Mono,
            revision: found.revision,
            generation: found.generation,
            lease: None,
        })
    }
}

/// Implemented by the image canvas, video, 3D, splats, panorama and covers.
///
/// All calls come from the interface thread. After a device loss the shell drops the surface and
/// makes a new one.
pub trait MediaSurface {
    /// Records offscreen work into `cx.encoder` and picks up new textures. Called once per frame
    /// before the final pass, and says when it wants the next one.
    fn prepare(&mut self, cx: &mut FrameCx<'_>) -> Next;

    /// Picture for flights, thumbnails and copies, always one plain quad. `None` while there is
    /// nothing to show. During a flight it is read again on every frame.
    fn frame(&self) -> Option<SurfaceFrame>;

    /// Draws into the final pass while at rest in the viewer. The scissor rectangle is already set
    /// to `cx.viewport`. Sets its own pipeline and bind groups and relies on no others.
    fn draw(&self, pass: &mut wgpu::RenderPass<'_>, cx: &DrawCx<'_>);
}

/// When a surface has to be drawn again without any input.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Next {
    /// Not before something changes. The window may sleep.
    Idle,
    /// The next refresh.
    Now,
    /// A frame that is presented at this time, for example the next picture of an animation.
    At(Instant),
}

/// For [`MediaSurface::prepare`].
pub struct FrameCx<'a> {
    pub gpu: &'a GpuContext,
    /// The one encoder of the frame. Do not submit.
    pub encoder: &'a mut wgpu::CommandEncoder,
    pub textures: &'a dyn SurfaceStore,
    /// Area of the surface in physical pixels of the window.
    pub viewport: Rect,
    /// Physical pixels per logical pixel. The canvas needs it for line widths only.
    pub scale: f32,
    /// When this frame is expected on screen. Read no other clock.
    pub time: Instant,
    /// A flight or a drag is under way, so work that can wait should wait.
    pub moving: bool,
}

/// For [`MediaSurface::draw`].
pub struct DrawCx<'a> {
    pub gpu: &'a GpuContext,
    /// Area of the surface in physical pixels of the window.
    pub viewport: Rect,
    /// Size of the whole target in physical pixels.
    pub target: [u32; 2],
    pub scale: f32,
    /// How linear Rec.2020 becomes the values of the target.
    pub display: &'a DisplayTransform,
    /// sRGB colour behind the media. The target already has it.
    pub canvas: [u8; 3],
}
