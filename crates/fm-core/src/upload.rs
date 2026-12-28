//! The way of pixels from decode threads into GPU memory. The renderer implements it, the engine
//! calls it, and neither knows the other.

use crate::{Cancel, Size, SourceKey, ThumbBucket};

/// Names one texture. Equal keys mean equal pixels, on every run and in every window.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub struct SurfaceKey {
    pub source: SourceKey,
    /// Counts from 0.
    pub page: u32,
    pub stage: SurfaceStage,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum SurfaceStage {
    /// Oriented and in sRGB, unlike the other stages.
    Thumb(ThumbBucket),
    /// The same in 32 x 32 texels, squeezed into the square. It is drawn into the shape of the
    /// picture until something better is there.
    Tiny,
    /// The version stored in the file.
    Preview,
    /// Reduced to this stored size.
    Fit(Size),
    Full,
    Tile {
        level: u8,
        x: u32,
        y: u32,
    },
}

/// Takes pictures from decode threads. `fm-gpu` implements it over mapped staging memory,
/// `fm-testkit` in plain memory for tests.
///
/// The engine gets it through `Engine::gpu_ready` once a device exists, and a new one after a
/// device loss. All calls are allowed from any thread at the same time.
pub trait Uploader: Send + Sync {
    fn limits(&self) -> GpuLimits;

    /// Reserves a texture. Does not wait. On [`UploadError::NotReady`] and
    /// [`UploadError::OverBudget`] the engine keeps its copy in main memory and asks again later.
    fn begin(&self, desc: &TextureDesc) -> Result<Box<dyn UploadLease>, UploadError>;

    /// Several small pictures at once, each with all of its rows. Those that are there already are
    /// left out. After an error [`Uploader::resident`] tells which ones have found a place.
    fn upload_all(&self, pictures: &[(TextureDesc, &[u8])]) -> Result<(), UploadError> {
        let cancel = Cancel::new();
        for (desc, rows) in pictures {
            if !self.resident(&desc.key) {
                let mut lease = self.begin(desc)?;
                lease.write(0, rows, &cancel)?;
                lease.finish()?;
            }
        }
        Ok(())
    }

    /// Whether the texture is complete or on its way, so that a second upload would be wasted.
    fn resident(&self, key: &SurfaceKey) -> bool;

    /// Textures that will not be wanted soon and may go first. Frames that still hold one keep it
    /// alive.
    fn retire(&self, keys: &[SurfaceKey]);

    /// Changes the class, for example when a neighbour becomes the item on screen. Unknown keys
    /// are ignored.
    fn reclassify(&self, key: &SurfaceKey, class: TextureClass);
}

/// One texture that is being filled by one thread.
///
/// Rows are copied in, since wgpu maps staging memory as write only and lends no `&mut [u8]`.
/// Dropping the lease before [`UploadLease::finish`] discards the texture.
pub trait UploadLease: Send {
    /// Copies whole rows, or rows of blocks for a compressed format, starting at row `first`.
    /// `rows` holds them without padding, so its length is a multiple of `UploadFormat::row_bytes`.
    /// The implementation adds the padding of the GPU.
    ///
    /// Calls come from top to bottom without gaps, in bands of any height. Blocks while all staging
    /// buffers are in use and returns [`UploadError::Cancelled`] when `cancel` fires. Never call it
    /// on the interface thread, which has to run for buffers to become free.
    fn write(&mut self, first: u32, rows: &[u8], cancel: &Cancel) -> Result<(), UploadError>;

    /// Queues the rest of the copy and wakes the interface. The texture appears under its key in
    /// the next frame, complete. Fails with [`UploadError::Incomplete`] when rows are missing.
    fn finish(self: Box<Self>) -> Result<(), UploadError>;
}

/// The texture to make.
#[derive(Clone, Debug, PartialEq)]
pub struct TextureDesc {
    pub key: SurfaceKey,
    /// Stored size in pixels, before the orientation is applied.
    pub size: Size,
    pub format: UploadFormat,
    pub alpha: TextureAlpha,
    /// Linear light in the primaries of the picture to linear Rec.2020, column by column.
    pub to_working: [[f32; 3]; 3],
    /// Build a mip chain after the copy. For pictures that are drawn below their size.
    pub mips: bool,
    pub class: TextureClass,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum UploadFormat {
    /// 8 bits per channel with the sRGB curve, whatever the primaries are.
    Rgba8Srgb,
    /// Linear half floats in the byte order of the machine, 1.0 is SDR white.
    Rgba16Float,
    /// The same with light above SDR white, which a display without HDR has to press together.
    Rgba16FloatHdr,
    /// Blocks of 4 x 4 pixels, only for thumbnails. An adapter that cannot read them gets the
    /// pixels, which the lease takes care of.
    Bc7Srgb,
    /// The same for [`SurfaceStage::Tiny`]. A pixel is opaque or not there.
    Bc1Srgb,
}

impl UploadFormat {
    /// Side of the smallest unit that is stored on its own.
    pub const fn block_side(self) -> u32 {
        match self {
            Self::Rgba8Srgb | Self::Rgba16Float | Self::Rgba16FloatHdr => 1,
            Self::Bc7Srgb | Self::Bc1Srgb => 4,
        }
    }

    pub const fn block_bytes(self) -> u32 {
        match self {
            Self::Rgba8Srgb => 4,
            Self::Rgba16Float | Self::Rgba16FloatHdr | Self::Bc1Srgb => 8,
            Self::Bc7Srgb => 16,
        }
    }

    /// Bytes of one row, or row of blocks, without padding.
    pub const fn row_bytes(self, width: u32) -> u64 {
        width.div_ceil(self.block_side()) as u64 * self.block_bytes() as u64
    }

    pub const fn rows(self, height: u32) -> u32 {
        height.div_ceil(self.block_side())
    }
}

/// Decoders give straight alpha, the conversion step premultiplies.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum TextureAlpha {
    /// The alpha channel is ignored.
    Opaque,
    /// Multiplied in linear light, before the sRGB curve is applied.
    Premultiplied,
}

/// How long a texture stays when memory runs short. Later classes go first.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum TextureClass {
    /// On screen or in a flight. Never evicted.
    Pinned,
    Neighbour,
    Tile,
    Thumb,
    Idle,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct GpuLimits {
    /// Larger pictures need tiles.
    pub max_side: u32,
    /// Bytes for all textures together.
    pub texture_budget: u64,
    /// The textures live in main memory and count against the process.
    pub shared_memory: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum UploadError {
    /// There is no device yet, or it was lost.
    #[error("the GPU is not ready")]
    NotReady,
    /// Only pinned textures are left.
    #[error("the GPU memory budget is used up")]
    OverBudget,
    #[error("the picture is larger than the GPU takes")]
    TooLarge,
    #[error("rows of the picture are missing")]
    Incomplete,
    #[error("cancelled")]
    Cancelled,
    #[error("the GPU refused the upload: {0}")]
    Gpu(String),
}
