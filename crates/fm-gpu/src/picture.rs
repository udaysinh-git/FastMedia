use crate::GpuContext;
use crate::color::{Mat3, SRGB_TO_REC2020};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PictureFormat {
    /// 8 bits per channel with the sRGB curve, whatever the primaries are.
    Rgba8Srgb,
    /// Linear half floats, 1.0 is SDR white.
    Rgba16Float,
    /// The same with light above SDR white.
    Rgba16FloatHdr,
}

impl PictureFormat {
    pub fn bytes_per_pixel(self) -> u32 {
        match self {
            Self::Rgba8Srgb => 4,
            Self::Rgba16Float | Self::Rgba16FloatHdr => 8,
        }
    }

    fn texture_format(self) -> wgpu::TextureFormat {
        match self {
            Self::Rgba8Srgb => wgpu::TextureFormat::Rgba8UnormSrgb,
            Self::Rgba16Float | Self::Rgba16FloatHdr => wgpu::TextureFormat::Rgba16Float,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PictureAlpha {
    /// The alpha channel is ignored.
    Opaque,
    Straight,
    /// Multiplied in linear light.
    Premultiplied,
}

/// Decoded pixels in main memory.
#[derive(Debug, Clone, Copy)]
pub struct PictureData<'a> {
    pub width: u32,
    pub height: u32,
    pub bytes_per_row: u32,
    pub pixels: &'a [u8],
    pub format: PictureFormat,
    pub alpha: PictureAlpha,
    /// Primaries of the picture to linear Rec.2020.
    pub to_working: Mat3,
}

impl<'a> PictureData<'a> {
    /// Opaque 8-bit RGBA in sRGB without padding between rows.
    pub fn srgb8(width: u32, height: u32, pixels: &'a [u8]) -> Self {
        Self {
            width,
            height,
            bytes_per_row: width.saturating_mul(4),
            pixels,
            format: PictureFormat::Rgba8Srgb,
            alpha: PictureAlpha::Opaque,
            to_working: SRGB_TO_REC2020,
        }
    }

    fn check(&self, max_side: u32) -> Result<(), PictureError> {
        let Self { width, height, .. } = *self;
        if width == 0 || height == 0 {
            return Err(PictureError::Empty);
        }
        if width > max_side || height > max_side {
            return Err(PictureError::TooLarge {
                width,
                height,
                max_side,
            });
        }
        let row = u64::from(width) * u64::from(self.format.bytes_per_pixel());
        let needed = u64::from(self.bytes_per_row) * u64::from(height - 1) + row;
        if u64::from(self.bytes_per_row) < row || (self.pixels.len() as u64) < needed {
            return Err(PictureError::TooShort);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PictureError {
    #[error("the picture has no pixels")]
    Empty,
    #[error("the picture has {width} x {height} pixels, this GPU takes {max_side} on a side")]
    TooLarge {
        width: u32,
        height: u32,
        max_side: u32,
    },
    #[error("the pixel data is shorter than its size says")]
    TooShort,
    /// Most often there is not enough GPU memory.
    #[error("the GPU refused the picture: {0}")]
    Gpu(String),
}

/// A picture in GPU memory.
#[derive(Debug, Clone)]
pub struct PictureTexture {
    pub(crate) view: wgpu::TextureView,
    pub(crate) alpha: PictureAlpha,
    pub(crate) to_working: Mat3,
    pub(crate) is_hdr: bool,
    size: [u32; 2],
    generation: u64,
}

impl PictureTexture {
    /// Copies the pixels to the GPU. Works on any thread.
    pub fn upload(gpu: &GpuContext, data: &PictureData<'_>) -> Result<Self, PictureError> {
        data.check(gpu.caps.max_texture_2d)?;
        gpu.checked(|| Self::create(gpu, data))
            .map_err(|e| PictureError::Gpu(e.to_string()))
    }

    fn create(gpu: &GpuContext, data: &PictureData<'_>) -> Self {
        let size = wgpu::Extent3d {
            width: data.width,
            height: data.height,
            depth_or_array_layers: 1,
        };
        let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("picture"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: data.format.texture_format(),
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        gpu.queue.write_texture(
            texture.as_image_copy(),
            data.pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(data.bytes_per_row),
                rows_per_image: None,
            },
            size,
        );
        Self {
            view: texture.create_view(&wgpu::TextureViewDescriptor::default()),
            alpha: data.alpha,
            to_working: data.to_working,
            is_hdr: data.format == PictureFormat::Rgba16FloatHdr,
            size: [data.width, data.height],
            generation: gpu.generation,
        }
    }

    /// Size as stored, before the orientation is applied.
    pub fn size(&self) -> [u32; 2] {
        self.size
    }

    /// The device this texture belongs to, see [`GpuContext::generation`].
    pub fn generation(&self) -> u64 {
        self.generation
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_checked_before_the_driver_sees_them() {
        let pixels = [0; 32];
        assert_eq!(PictureData::srgb8(2, 4, &pixels).check(4), Ok(()));
        assert_eq!(
            PictureData::srgb8(0, 4, &pixels).check(4),
            Err(PictureError::Empty)
        );
        assert_eq!(
            PictureData::srgb8(3, 4, &pixels).check(4),
            Err(PictureError::TooShort)
        );
        assert_eq!(
            PictureData::srgb8(5, 1, &pixels).check(4),
            Err(PictureError::TooLarge {
                width: 5,
                height: 1,
                max_side: 4
            })
        );
    }

    #[test]
    fn the_last_row_needs_no_padding() {
        let pixels = [0; 24];
        let padded = PictureData {
            bytes_per_row: 16,
            ..PictureData::srgb8(2, 2, &pixels)
        };
        assert_eq!(padded.check(4), Ok(()));
        let overlapping = PictureData {
            bytes_per_row: 4,
            ..padded
        };
        assert_eq!(overlapping.check(4), Err(PictureError::TooShort));
    }
}
