use std::sync::Arc;
use std::{env, thread};

use fm_gpu::wgpu;
use fm_gpu::{GpuContext, GpuOptions, Software};

use crate::Image;

/// Set to `required` where a software adapter must exist, so that CI cannot skip by accident.
const VARIABLE: &str = "FM_GPU_TESTS";

/// The adapter of [`headless`]. Metal has no software adapter, so macOS uses the real one.
pub const TEST_ADAPTER: Software = if cfg!(target_os = "macos") {
    Software::LastResort
} else {
    Software::Only
};

/// Opens WARP or lavapipe, or the GPU on macOS. Without one it says so and returns `None`, and the
/// test should end. In CI that is an error on macOS, where every machine has a GPU.
///
/// A GPU error in the test panics.
pub fn headless() -> Option<GpuContext> {
    let options = GpuOptions {
        software: TEST_ADAPTER,
        ..Default::default()
    };
    match GpuContext::open(&options) {
        Ok(gpu) => {
            eprintln!("GPU test on {}", gpu.caps);
            gpu.device
                .on_uncaptured_error(Arc::new(|error: wgpu::Error| {
                    if thread::panicking() {
                        eprintln!("GPU error: {error}");
                    } else {
                        panic!("GPU error: {error}");
                    }
                }));
            Some(gpu)
        }
        Err(error) => {
            let required = env::var(VARIABLE).is_ok_and(|value| value == "required")
                || cfg!(target_os = "macos") && env::var_os("CI").is_some();
            assert!(
                !required,
                "GPU tests are required here, but there is {error}"
            );
            eprintln!("skipped, {error}");
            None
        }
    }
}

/// Lets `draw` fill a texture of 8-bit RGBA or BGRA pixels and reads it back.
pub fn render(
    gpu: &GpuContext,
    [width, height]: [u32; 2],
    format: wgpu::TextureFormat,
    draw: impl FnOnce(&wgpu::TextureView),
) -> Image {
    let target = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("test target"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    draw(&target.create_view(&wgpu::TextureViewDescriptor::default()));
    read_back(gpu, &target)
}

/// Copies a texture of 8-bit RGBA or BGRA pixels to main memory. It needs `COPY_SRC`.
pub fn read_back(gpu: &GpuContext, texture: &wgpu::Texture) -> Image {
    use wgpu::TextureFormat::{Bgra8Unorm, Bgra8UnormSrgb, Rgba8Unorm, Rgba8UnormSrgb};

    let swap = match texture.format() {
        Rgba8Unorm | Rgba8UnormSrgb => false,
        Bgra8Unorm | Bgra8UnormSrgb => true,
        other => panic!("cannot read back {other:?}"),
    };
    let (width, height) = (texture.width(), texture.height());
    let row = width * 4;
    let padded = row.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("read back"),
        size: u64::from(padded) * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded),
                rows_per_image: None,
            },
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    gpu.queue.submit([encoder.finish()]);
    buffer.map_async(wgpu::MapMode::Read, .., |result| {
        result.expect("mapping the copy")
    });
    gpu.device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("waiting for the GPU");
    let mapped = buffer.get_mapped_range(..).expect("the buffer is mapped");
    let pixels = mapped
        .chunks_exact(padded as usize)
        .flat_map(|line| line[..row as usize].as_chunks::<4>().0)
        .map(|&[a, g, b, alpha]| {
            if swap {
                [b, g, a, alpha]
            } else {
                [a, g, b, alpha]
            }
        })
        .collect();
    Image {
        width,
        height,
        pixels,
    }
}
