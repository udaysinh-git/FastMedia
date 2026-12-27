//! Draws the first frame before the interface exists: canvas colour, title strip, picture.

use crate::color::Mat3;
use crate::{
    DisplayTransform, Encoding, GpuContext, PictureAlpha, PictureTexture, REC2020, Rect,
    ShaderError, ShaderLibrary,
};

const DISPLAY_BYTES: usize = 64;
const DRAW_BYTES: usize = 112;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Sampling {
    /// For a picture drawn at 100%, and for large zoom.
    #[default]
    Nearest,
    Linear,
}

#[derive(Debug, Clone, Copy)]
pub struct PictureDraw<'a> {
    pub picture: &'a PictureTexture,
    /// Where it appears, in physical pixels.
    pub dst: Rect,
    /// Part of the oriented picture to show, 0 to 1.
    pub src: Rect,
    /// EXIF orientation, 1 to 8. Other values count as 1.
    pub orientation: u8,
    pub sampling: Sampling,
}

impl<'a> PictureDraw<'a> {
    /// The whole picture, upright, without filtering.
    pub fn new(picture: &'a PictureTexture, dst: Rect) -> Self {
        Self {
            picture,
            dst,
            src: Rect::UNIT,
            orientation: 1,
            sampling: Sampling::Nearest,
        }
    }
}

/// The title strip along the top edge while there is no text yet.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Strip {
    /// Physical pixels.
    pub height: f32,
    pub color: [u8; 3],
}

/// Colours are 8-bit sRGB.
#[derive(Debug, Clone, Copy, Default)]
pub struct FirstFrame<'a> {
    pub canvas: [u8; 3],
    pub strip: Option<Strip>,
    pub picture: Option<PictureDraw<'a>>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PipelineError {
    #[error(transparent)]
    Shader(#[from] ShaderError),
    #[error("the GPU refused the pipeline: {0}")]
    Gpu(String),
}

pub struct FirstPipeline {
    pipeline: wgpu::RenderPipeline,
    format: wgpu::TextureFormat,
    draw_layout: wgpu::BindGroupLayout,
    display: wgpu::Buffer,
    display_group: wgpu::BindGroup,
    strip: wgpu::Buffer,
    picture: wgpu::Buffer,
    nearest: wgpu::Sampler,
    linear: wgpu::Sampler,
    /// The strip has no picture, but its bind group needs one.
    blank: wgpu::TextureView,
    generation: u64,
}

impl FirstPipeline {
    /// Compiles the pipeline for surfaces of one format. Works on any thread.
    pub fn new(
        gpu: &GpuContext,
        shaders: &ShaderLibrary,
        format: wgpu::TextureFormat,
    ) -> Result<Self, PipelineError> {
        gpu.checked(|| Self::create(gpu, shaders, format))
            .map_err(|e| PipelineError::Gpu(e.to_string()))?
            .map_err(PipelineError::Shader)
    }

    fn create(
        gpu: &GpuContext,
        shaders: &ShaderLibrary,
        format: wgpu::TextureFormat,
    ) -> Result<Self, ShaderError> {
        let device = &gpu.device;
        let module = shaders.module(device, "first")?;
        let uniform = |size: usize| wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: wgpu::BufferSize::new(size as u64),
        };
        let entry = |binding, visibility, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty,
            count: None,
        };
        let fragment = wgpu::ShaderStages::FRAGMENT;
        let display_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("display"),
            entries: &[entry(0, fragment, uniform(DISPLAY_BYTES))],
        });
        let draw_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("first draw"),
            entries: &[
                entry(0, wgpu::ShaderStages::VERTEX_FRAGMENT, uniform(DRAW_BYTES)),
                entry(
                    1,
                    fragment,
                    wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                ),
                entry(
                    2,
                    fragment,
                    wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                ),
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("first"),
            bind_group_layouts: &[Some(&display_layout), Some(&draw_layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("first"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let sampler = |label, filter| {
            device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some(label),
                mag_filter: filter,
                min_filter: filter,
                ..Default::default()
            })
        };
        let blank = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("blank"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let buffer = |label, size: usize| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: size as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let display = buffer("display", DISPLAY_BYTES);
        let display_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("display"),
            layout: &display_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: display.as_entire_binding(),
            }],
        });
        Ok(Self {
            pipeline,
            format,
            draw_layout,
            display,
            display_group,
            strip: buffer("first strip", DRAW_BYTES),
            picture: buffer("first picture", DRAW_BYTES),
            nearest: sampler("nearest", wgpu::FilterMode::Nearest),
            linear: sampler("linear", wgpu::FilterMode::Linear),
            blank: blank.create_view(&wgpu::TextureViewDescriptor::default()),
            generation: gpu.generation,
        })
    }

    pub fn format(&self) -> wgpu::TextureFormat {
        self.format
    }

    /// The device this pipeline belongs to, see [`GpuContext::generation`].
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Clears `target` to the canvas colour, draws the frame and submits it. `size` is the size
    /// of the target in pixels.
    pub fn render(
        &self,
        gpu: &GpuContext,
        target: &wgpu::TextureView,
        size: [u32; 2],
        display: &DisplayTransform,
        frame: &FirstFrame<'_>,
    ) {
        write(gpu, &self.display, &display_words(display));
        let strip = frame.strip.map(|strip| {
            let dst = Rect::new(0.0, 0.0, size[0] as f32, strip.height);
            let color = display.encode_srgb8(strip.color);
            write(gpu, &self.strip, &strip_words(dst, size, color));
            self.draw_group(gpu, &self.strip, &self.blank, &self.nearest)
        });
        let picture = frame.picture.as_ref().map(|draw| {
            write(gpu, &self.picture, &picture_words(draw, size));
            let sampler = match draw.sampling {
                Sampling::Nearest => &self.nearest,
                Sampling::Linear => &self.linear,
            };
            self.draw_group(gpu, &self.picture, &draw.picture.view, sampler)
        });

        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let [r, g, b, a] = display.encode_srgb8(frame.canvas).map(f64::from);
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("first"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color { r, g, b, a }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.display_group, &[]);
            for group in [&picture, &strip].into_iter().flatten() {
                pass.set_bind_group(1, group, &[]);
                pass.draw(0..4, 0..1);
            }
        }
        gpu.queue.submit([encoder.finish()]);
    }

    fn draw_group(
        &self,
        gpu: &GpuContext,
        uniform: &wgpu::Buffer,
        view: &wgpu::TextureView,
        sampler: &wgpu::Sampler,
    ) -> wgpu::BindGroup {
        gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("first draw"),
            layout: &self.draw_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        })
    }
}

fn write(gpu: &GpuContext, buffer: &wgpu::Buffer, words: &[u32]) {
    gpu.queue
        .write_buffer(buffer, 0, bytemuck::cast_slice(words));
}

/// Fills the words of a uniform buffer in the order and with the padding of WGSL.
struct Words<const N: usize> {
    words: [u32; N],
    used: usize,
}

impl<const N: usize> Words<N> {
    fn new() -> Self {
        Self {
            words: [0; N],
            used: 0,
        }
    }

    fn floats(mut self, values: &[f32]) -> Self {
        for value in values {
            self.words[self.used] = value.to_bits();
            self.used += 1;
        }
        self
    }

    fn matrix(self, m: &Mat3) -> Self {
        m.iter()
            .fold(self, |words, [x, y, z]| words.floats(&[*x, *y, *z, 0.0]))
    }

    fn int(mut self, value: u32) -> Self {
        self.words[self.used] = value;
        self.used += 1;
        self
    }
}

fn display_words(display: &DisplayTransform) -> [u32; DISPLAY_BYTES / 4] {
    let (mode, sdr_scale) = match display.encoding {
        Encoding::SrgbCurve => (0, 1.0),
        Encoding::Linear { sdr_white } => (1, sdr_white),
    };
    Words::new()
        .matrix(&display.to_display)
        .int(mode)
        .floats(&[sdr_scale])
        .words
}

fn picture_words(draw: &PictureDraw<'_>, target: [u32; 2]) -> [u32; DRAW_BYTES / 4] {
    let alpha = match draw.picture.alpha {
        PictureAlpha::Opaque => 0,
        PictureAlpha::Straight => 1,
        PictureAlpha::Premultiplied => 2,
    };
    let uv = uv_map(draw.src, draw.orientation);
    Words::new()
        .matrix(&draw.picture.to_working)
        .floats(&clip_rect(draw.dst, target))
        .floats(&uv.along_width)
        .floats(&uv.along_height)
        .floats(&uv.origin)
        .int(alpha)
        .int(0)
        .words
}

fn strip_words(dst: Rect, target: [u32; 2], color: [f32; 4]) -> [u32; DRAW_BYTES / 4] {
    Words::new()
        .matrix(&REC2020)
        .floats(&clip_rect(dst, target))
        .floats(&[0.0; 6])
        .int(0)
        .int(1)
        .floats(&color)
        .words
}

/// Top left corner and size in clip space, where y points up.
fn clip_rect(dst: Rect, target: [u32; 2]) -> [f32; 4] {
    let [width, height] = target.map(|v| v.max(1) as f32);
    [
        dst.x / width * 2.0 - 1.0,
        1.0 - dst.y / height * 2.0,
        dst.width / width * 2.0,
        -dst.height / height * 2.0,
    ]
}

#[derive(Debug, PartialEq)]
struct UvMap {
    origin: [f32; 2],
    along_width: [f32; 2],
    along_height: [f32; 2],
}

fn uv_map(src: Rect, orientation: u8) -> UvMap {
    let stored = |x: f32, y: f32| match orientation {
        2 => [1.0 - x, y],
        3 => [1.0 - x, 1.0 - y],
        4 => [x, 1.0 - y],
        5 => [y, x],
        6 => [y, 1.0 - x],
        7 => [1.0 - y, 1.0 - x],
        8 => [1.0 - y, x],
        _ => [x, y],
    };
    let origin = stored(src.x, src.y);
    let right = stored(src.x + src.width, src.y);
    let below = stored(src.x, src.y + src.height);
    UvMap {
        origin,
        along_width: [right[0] - origin[0], right[1] - origin[1]],
        along_height: [below[0] - origin[0], below[1] - origin[1]],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_space_covers_the_target() {
        let full = clip_rect(Rect::new(0.0, 0.0, 200.0, 100.0), [200, 100]);
        assert_eq!(full, [-1.0, 1.0, 2.0, -2.0]);
    }

    #[test]
    fn a_crop_is_taken_from_the_turned_picture() {
        // Orientation 6: the top of the upright picture is the left edge of the stored one.
        let top_half = Rect::new(0.0, 0.0, 1.0, 0.5);
        let expected = UvMap {
            origin: [0.0, 1.0],
            along_width: [0.0, -1.0],
            along_height: [0.5, 0.0],
        };
        assert_eq!(uv_map(top_half, 6), expected);
    }

    #[test]
    fn unknown_orientations_count_as_upright() {
        assert_eq!(uv_map(Rect::UNIT, 0), uv_map(Rect::UNIT, 1));
        assert_eq!(uv_map(Rect::UNIT, 9), uv_map(Rect::UNIT, 1));
    }

    /// Word offsets of the members and the size of a struct in `first.wgsl`.
    fn layout(name: &str) -> (Vec<usize>, usize) {
        let source = ShaderLibrary::new().assemble("first").unwrap();
        let module = wgpu::naga::front::wgsl::parse_str(&source).unwrap();
        let (_, found) = module
            .types
            .iter()
            .find(|(_, t)| t.name.as_deref() == Some(name))
            .unwrap();
        let wgpu::naga::TypeInner::Struct { members, span } = &found.inner else {
            panic!("{name} is no struct")
        };
        (
            members.iter().map(|m| m.offset as usize / 4).collect(),
            *span as usize,
        )
    }

    #[test]
    fn uniforms_have_the_layout_of_the_shader() {
        let (offsets, bytes) = layout("Draw");
        assert_eq!(bytes, DRAW_BYTES);
        let words = strip_words(Rect::UNIT, [1, 1], [0.25, 0.5, 0.75, 1.0]);
        let [.., solid, color] = offsets[..] else {
            panic!("{offsets:?}")
        };
        assert_eq!(words[solid], 1);
        assert_eq!(
            words[color..]
                .iter()
                .map(|w| f32::from_bits(*w))
                .sum::<f32>(),
            2.5
        );

        let (offsets, bytes) = layout("Display");
        assert_eq!(bytes, DISPLAY_BYTES);
        let words = display_words(&DisplayTransform::sc_rgb(2.5));
        assert_eq!(
            (words[offsets[1]], f32::from_bits(words[offsets[2]])),
            (1, 2.5)
        );
    }
}
