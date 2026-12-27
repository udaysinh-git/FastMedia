use std::fmt;
use std::sync::Arc;

use fm_core::{
    GpuLimits, SurfaceKey, TextureAlpha, TextureClass, TextureDesc, UploadError, UploadLease,
    Uploader,
};

use crate::GpuContext;
use crate::color::Mat3;

/// The textures of all pictures on one device, with the staging memory that fills them.
///
/// One per [`GpuContext`]; after a device loss a new one replaces it. The engine sees it as an
/// [`Uploader`] and calls it from decode threads. `record` and `submitted` belong to the interface
/// thread. `fm-scene` implements its `SurfaceStore` for it.
///
/// The staging memory is eight buffers of 8 MiB, 02 section 4.
#[derive(Debug)]
pub struct TexturePool {
    max_side: u32,
}

/// Gets the keys of textures that are gone.
pub type EvictedFn = dyn Fn(&[SurfaceKey]) + Send + Sync;

/// How the pool reports back. Both are called from any thread and must not block.
#[derive(Clone)]
pub struct PoolHooks {
    /// A texture is ready to be copied, so a frame with `Dirty::MEDIA` is due.
    pub wake: Arc<dyn Fn() + Send + Sync>,
    /// Goes to `Engine::texture_evicted`.
    pub evicted: Arc<EvictedFn>,
}

impl fmt::Debug for PoolHooks {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PoolHooks").finish_non_exhaustive()
    }
}

/// A complete texture of the pool. Holding a clone keeps it in GPU memory.
#[derive(Clone, Debug)]
pub struct PoolTexture {
    /// All mips of the picture.
    pub view: wgpu::TextureView,
    /// Stored size, before the orientation is applied.
    pub size: [u32; 2],
    pub alpha: TextureAlpha,
    pub to_working: Mat3,
    pub mips: u32,
    /// See [`GpuContext::generation`].
    pub generation: u64,
}

impl TexturePool {
    pub fn new(gpu: &GpuContext, _hooks: PoolHooks) -> Arc<Self> {
        Arc::new(Self {
            max_side: gpu.caps.max_texture_2d,
        })
    }

    /// Records the copies and mips that wait, as the first work of a frame. Stops after about
    /// `max_bytes` and returns true when more is waiting. `u64::MAX` is for the first picture,
    /// 8 MiB for a frame of a flight, 32 MiB for all others.
    pub fn record(
        &self,
        _gpu: &GpuContext,
        _encoder: &mut wgpu::CommandEncoder,
        _max_bytes: u64,
    ) -> bool {
        false
    }

    /// Call it right after the submit of the encoder that `record` was given. It gives the staging
    /// buffers back.
    pub fn submitted(&self, _gpu: &GpuContext) {}

    /// The texture once `record` has written it completely, else `None`. A call counts as a use for
    /// the eviction order.
    pub fn texture(&self, _key: &SurfaceKey) -> Option<PoolTexture> {
        None
    }
}

impl Uploader for TexturePool {
    fn limits(&self) -> GpuLimits {
        GpuLimits {
            max_side: self.max_side,
            texture_budget: 0,
            shared_memory: false,
        }
    }

    fn begin(&self, _: &TextureDesc) -> Result<Box<dyn UploadLease>, UploadError> {
        Err(UploadError::NotReady)
    }

    fn resident(&self, _: &SurfaceKey) -> bool {
        false
    }

    fn retire(&self, _: &[SurfaceKey]) {}

    fn reclassify(&self, _: &SurfaceKey, _: TextureClass) {}
}
