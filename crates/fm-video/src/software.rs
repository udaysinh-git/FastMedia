//! Frames through main memory: mpv converts and scales them on the CPU. Works everywhere.

use fm_core::tune;
use std::sync::Arc;
use std::time::Instant;

use fm_core::TextureAlpha;
use fm_gpu::{GpuContext, Mat3, P3_TO_REC2020, REC2020, SRGB_TO_REC2020, wgpu};
use fm_mpv_sys::RenderContext;
use fm_scene::{EyeLayout, SourceEncoding, SurfaceFrame};

use crate::port::{Drawn, Exchange, FramePort, PortError};
use crate::tone::{Curve, FrameMapper};

/// mpv asks for it, for the start of the pixels and for each row.
const ALIGNMENT: usize = 64;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

/// How the values of a film are meant. mpv scales with swscale, which only knows the matrix, so the
/// rest is done here.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Colors {
    /// BT.709, and films that say nothing.
    #[default]
    Usual,
    DisplayP3,
    Bt2020,
    Hdr(Curve),
}

impl Colors {
    /// In the words of mpv.
    pub fn new(primaries: &str, gamma: &str) -> Self {
        match (primaries, gamma) {
            (_, "pq") => Self::Hdr(Curve::Pq),
            (_, "hlg") => Self::Hdr(Curve::Hlg),
            ("bt.2020", _) => Self::Bt2020,
            ("display-p3" | "dci-p3", _) => Self::DisplayP3,
            _ => Self::Usual,
        }
    }

    fn to_working(self) -> Mat3 {
        match self {
            Self::Usual | Self::Hdr(_) => SRGB_TO_REC2020,
            Self::DisplayP3 => P3_TO_REC2020,
            Self::Bt2020 => REC2020,
        }
    }
}

pub(crate) struct SoftwarePort {
    /// Knows the colours of the film.
    exchange: Arc<Exchange>,
    mapper: Option<FrameMapper>,
    pixels: Vec<u8>,
    slots: Vec<Slot>,
    /// Size and device of the slots.
    made_for: Option<([u32; 2], u64)>,
}

struct Slot {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    /// Shared with every frame that shows the texture.
    lease: Arc<()>,
}

impl SoftwarePort {
    pub fn new(exchange: Arc<Exchange>) -> Self {
        Self {
            exchange,
            mapper: None,
            pixels: Vec::new(),
            slots: Vec::new(),
            made_for: None,
        }
    }
}

impl FramePort for SoftwarePort {
    fn draw(
        &mut self,
        mpv: &mut RenderContext,
        gpu: &GpuContext,
        size: [u32; 2],
    ) -> Result<Drawn, PortError> {
        let size = capped(size, gpu.caps.max_texture_2d);
        let stride = (size[0] as usize * 4).next_multiple_of(ALIGNMENT);
        let bytes = stride * size[1] as usize;
        if self.pixels.len() < bytes + ALIGNMENT {
            self.pixels.resize(bytes + ALIGNMENT, 0);
        }
        // Up to the next multiple, which the extra bytes have room for.
        let start = self.pixels.as_ptr().align_offset(ALIGNMENT).min(ALIGNMENT);
        let pixels = &mut self.pixels[start..start + bytes];
        let begin = Instant::now();
        let colors = self.exchange.colors();
        mpv.draw(size, stride, pixels)?;
        if let Colors::Hdr(curve) = colors {
            let mapper = self.mapper.take().filter(|mapper| mapper.curve == curve);
            let mapper = mapper.unwrap_or_else(|| FrameMapper::new(curve));
            mapper.map(pixels);
            self.mapper = Some(mapper);
        }
        let picture = begin.elapsed();

        let made_for = Some((size, gpu.generation));
        if self.made_for != made_for {
            self.made_for = made_for;
            self.slots.clear();
        }
        let free = |slot: &Slot| Arc::strong_count(&slot.lease) == 1;
        let index = match self.slots.iter().position(free) {
            Some(index) => index,
            None => {
                self.slots.push(slot(gpu, size)?);
                self.slots.len() - 1
            }
        };
        let slot = &self.slots[index];
        gpu.queue.write_texture(
            slot.texture.as_image_copy(),
            &self.pixels[start..start + bytes],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(stride as u32),
                rows_per_image: None,
            },
            slot.texture.size(),
        );
        Ok(Drawn {
            frame: SurfaceFrame {
                view: slot.view.clone(),
                size,
                encoding: SourceEncoding::SrgbHardware,
                to_working: colors.to_working(),
                alpha: TextureAlpha::Opaque,
                gain_map: None,
                eyes: EyeLayout::Mono,
                revision: 0,
                generation: gpu.generation,
                lease: Some(slot.lease.clone()),
            },
            picture,
            hand_over: begin.elapsed() - picture,
        })
    }
}

fn slot(gpu: &GpuContext, [width, height]: [u32; 2]) -> Result<Slot, PortError> {
    let texture = gpu.checked(|| {
        gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("video frame"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        })
    });
    let texture = texture.map_err(|error| PortError::Gpu(error.to_string()))?;
    Ok(Slot {
        view: texture.create_view(&wgpu::TextureViewDescriptor::default()),
        texture,
        lease: Arc::new(()),
    })
}

/// Reduces the size to the most that this path can carry and keeps its shape.
fn capped([width, height]: [u32; 2], most: u32) -> [u32; 2] {
    let [long, short] = match tune::LARGEST_PICTURE.choice() {
        0 => [1920, 1080],
        1 => [2560, 1440],
        2 => [3840, 2160],
        _ => [u32::MAX; 2],
    };
    let room = if width >= height {
        [long, short]
    } else {
        [short, long]
    };
    let room = room.map(|side| f64::from(side.min(most)));
    let [w, h] = [width, height].map(|side| f64::from(side.max(1)));
    let scale = (room[0] / w).min(room[1] / h).min(1.0);
    [w, h].map(|side| ((side * scale).round() as u32).max(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_frames_are_reduced_to_1080p() {
        assert_eq!(capped([1280, 720], 8192), [1280, 720]);
        assert_eq!(capped([3840, 2160], 8192), [1920, 1080]);
        assert_eq!(capped([2160, 3840], 8192), [1080, 1920]);
        assert_eq!(capped([4096, 1716], 8192), [1920, 804]);
        assert_eq!(capped([5000, 1], 8192), [1920, 1]);
        assert_eq!(capped([1600, 900], 800), [800, 450]);
    }
}
