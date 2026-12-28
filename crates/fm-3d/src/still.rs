//! One picture of a model in main memory, for its thumbnail or a file.

use std::sync::Arc;
use std::sync::mpsc::channel;
use std::time::Duration;

use fm_core::{Alpha, PixelBuf, PixelFormat, Size};
use fm_gpu::{GpuContext, wgpu};
use fm_model::{Orbit, Scene};

use crate::anim::Posed;
use crate::model::{GpuModel, extent};
use crate::renderer::RenderError;
use crate::surface::{Look, ModelSurface};

/// A software adapter needs seconds for a large model.
const TIMEOUT: Duration = Duration::from_secs(20);

/// Draws all of the model from the first direction of the viewer, in a square of `edge` pixels with
/// a transparent background. `None` when nothing of it can be seen. Waits for the GPU, so not for
/// the interface thread.
pub fn still(
    gpu: &GpuContext,
    model: &Arc<GpuModel>,
    scene: &Scene,
    edge: u32,
) -> Result<Option<PixelBuf>, RenderError> {
    let root = scene.up.to_y_up();
    let mut camera = Orbit::default();
    let middle = root.transform_point3(scene.bounds.middle());
    camera.frame(middle, scene.radius, 1.0);
    let look = Look {
        camera,
        root,
        bounds: scene.bounds.moved(&root),
        ..Look::default()
    };
    shot(gpu, model, (look, None), [edge; 2], None)
}

/// Draws a model as `look` says, at a moment of a clip if there is one. Without a `background`, which is in sRGB, it is transparent.
/// `None` when nothing of the model can be seen. Waits for the GPU, so not for the interface
/// thread.
pub fn shot(
    gpu: &GpuContext,
    model: &Arc<GpuModel>,
    look: (Look, Option<Posed>),
    size: [u32; 2],
    background: Option<[u8; 3]>,
) -> Result<Option<PixelBuf>, RenderError> {
    let [width, height] = size.map(|side| side.clamp(1, gpu.caps.max_texture_2d));
    let row = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let drawn = gpu.checked(|| {
        let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("model still"),
            size: u64::from(row) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        let picture = ModelSurface::once(gpu, model, look, [width, height], &mut encoder)?;
        encoder.copy_texture_to_buffer(
            picture.texture().as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: None,
                },
            },
            extent([width, height]),
        );
        let submitted = gpu.queue.submit([encoder.finish()]);
        Ok::<_, RenderError>((buffer, submitted))
    })?;
    let (buffer, submitted) = drawn?;
    let (sender, mapped) = channel();
    buffer.map_async(wgpu::MapMode::Read, .., move |result| {
        // Nobody waits any more when this fails.
        let _ = sender.send(result);
    });
    let lost = |error: String| RenderError::NoAnswer(error);
    let waited = gpu.device.poll(wgpu::PollType::Wait {
        submission_index: Some(submitted),
        timeout: Some(TIMEOUT),
    });
    waited.map_err(|error| lost(error.to_string()))?;
    let result = mapped.recv_timeout(Duration::from_secs(1));
    let result = result.map_err(|error| lost(error.to_string()))?;
    result.map_err(|error| lost(error.to_string()))?;
    let bytes = buffer.get_mapped_range(..);
    let bytes = bytes.map_err(|error| lost(error.to_string()))?;

    let out = PixelBuf::new(
        PixelFormat::Rgba8,
        Size::new(width, height),
        Alpha::Straight,
    );
    let mut out = out.map_err(|error| lost(error.to_string()))?;
    out.color_assumed = false;
    let light: Vec<f32> = (0..=255_u8).map(to_light).collect();
    let behind = background.map(|color| color.map(to_light));
    let mut is_empty = true;
    let rows = bytes.chunks_exact(row as usize);
    for (from, to) in rows.zip(out.bytes_mut().chunks_exact_mut(width as usize * 4)) {
        let (from, _) = from[..width as usize * 4].as_chunks::<4>();
        for (from, to) in from.iter().zip(to.as_chunks_mut::<4>().0) {
            is_empty &= from[3] == 0;
            *to = match behind {
                Some(behind) => over(*from, behind, &light),
                None => straight(*from, &light),
            };
        }
    }
    Ok((!is_empty).then_some(out))
}

/// The renderer multiplies by alpha in linear light, and pictures in main memory do not.
fn straight([r, g, b, alpha]: [u8; 4], light: &[f32]) -> [u8; 4] {
    match alpha {
        0 => [0; 4],
        255 => [r, g, b, 255],
        _ => {
            let part = f32::from(alpha) / 255.0;
            let [r, g, b] = [r, g, b].map(|value| to_byte(light[usize::from(value)] / part));
            [r, g, b, alpha]
        }
    }
}

/// On a background in linear light.
fn over([r, g, b, alpha]: [u8; 4], behind: [f32; 3], light: &[f32]) -> [u8; 4] {
    let rest = 1.0 - f32::from(alpha) / 255.0;
    let mix = |value: u8, behind: f32| match alpha {
        255 => value,
        _ => to_byte(light[usize::from(value)] + behind * rest),
    };
    [mix(r, behind[0]), mix(g, behind[1]), mix(b, behind[2]), 255]
}

fn to_light(value: u8) -> f32 {
    let value = f32::from(value) / 255.0;
    if value <= 0.040_45 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

fn to_byte(light: f32) -> u8 {
    let light = light.clamp(0.0, 1.0);
    let value = if light <= 0.003_130_8 {
        light * 12.92
    } else {
        1.055 * light.powf(1.0 / 2.4) - 0.055
    };
    (value * 255.0).round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_background_shows_where_the_model_does_not() {
        let light: Vec<f32> = (0..=255_u8).map(to_light).collect();
        let behind = [40, 41, 42].map(to_light);
        assert_eq!(over([0; 4], behind, &light), [40, 41, 42, 255]);
        assert_eq!(over([9, 8, 7, 255], behind, &light), [9, 8, 7, 255]);
    }

    #[test]
    fn colours_survive_a_soft_edge() {
        let light: Vec<f32> = (0..=255_u8).map(to_light).collect();
        for value in [20_u8, 128, 250] {
            for alpha in [64_u8, 200] {
                let multiplied = to_byte(to_light(value) * f32::from(alpha) / 255.0);
                let [back, _, _, kept] = straight([multiplied, 0, 0, alpha], &light);
                assert!(back.abs_diff(value) <= 3, "{value} became {back}");
                assert_eq!(kept, alpha);
            }
        }
    }
}
