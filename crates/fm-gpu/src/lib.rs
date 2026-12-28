//! GPU device, surface, staging memory, budget, shader library and first pipeline.
//!
//! The only crate that names wgpu in its manifest. Others use [`fm_gpu::wgpu`](wgpu).

mod budget;
mod color;
mod context;
mod first;
mod mips;
mod native;
mod picture;
mod pool;
mod rect;
mod shader;
#[cfg(any(windows, test))]
mod shader_store;
mod staging;
mod surface;
mod uniform;

pub use wgpu;

pub use budget::ThumbLayer;
pub use color::{
    DisplayTransform, Encoding, Mat3, P3_TO_REC2020, REC2020, REC2020_TO_P3, REC2020_TO_SRGB,
    SRGB_TO_REC2020,
};
pub use context::{
    DeviceLost, Display, DisplaySource, GpuCaps, GpuContext, GpuError, GpuOptions, GpuPreference,
    Software,
};
pub use first::{FirstFrame, FirstPipeline, PictureDraw, PipelineError, Sampling, Strip};
pub use mips::{MipPipelines, level_count as mip_levels, record as record_mips};
pub use picture::{PictureAlpha, PictureData, PictureError, PictureFormat, PictureTexture};
pub use pool::{EvictedFn, PoolHooks, PoolTexture, TexturePool};
pub use rect::Rect;
pub use shader::{ShaderError, ShaderLibrary, keep_shaders};
pub use surface::{Acquired, SDR_FORMAT, SkipReason, SurfaceError, SurfaceOptions, WindowSurface};
pub use uniform::UniformWords;
