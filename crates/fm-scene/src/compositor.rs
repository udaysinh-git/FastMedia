use fm_gpu::{
    DisplayTransform, GpuContext, PipelineError, Rect, ShaderError, ShaderLibrary, UniformWords,
    wgpu,
};

use crate::quad::{MEDIA_BYTES, media_words};
use crate::{DrawCx, MediaQuad, MediaSurface};

/// Size of `LayerDraw` in `layer.wgsl`.
pub(crate) const LAYER_BYTES: usize = 32;

/// The window sized textures that egui paints into, and the final pass. One per window, used on
/// the interface thread, dropped after a device loss.
pub struct Compositor {
    size: [u32; 2],
    scale: f32,
    layers: [Option<LayerTexture>; 2],
    layer_pipeline: wgpu::RenderPipeline,
    layer_group: wgpu::BindGroupLayout,
    media_pipeline: wgpu::RenderPipeline,
    media_group: wgpu::BindGroupLayout,
    media: wgpu::Buffer,
    linear: wgpu::Sampler,
    display: wgpu::Buffer,
    display_group: wgpu::BindGroup,
    scrim: wgpu::Buffer,
    scrim_group: wgpu::BindGroup,
}

struct LayerTexture {
    view: wgpu::TextureView,
    draw: wgpu::Buffer,
    group: wgpu::BindGroup,
}

/// Both layers are [`Compositor::LAYER_FORMAT`] and hold sRGB encoded, premultiplied values.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Layer {
    /// Opaque. Cell plates and thumbnails are drawn first, so egui paints with `LoadOp::Load`.
    Browser,
    /// Everything above the media. egui clears it to transparent.
    Chrome,
}

/// Contents of the final pass, from back to front in the order of the fields.
pub struct Scene<'a> {
    /// sRGB colour behind the media.
    pub canvas: [u8; 3],
    /// Draw the browser layer.
    pub browser: bool,
    /// 0 to 1, how much of the canvas colour covers the browser during a flight.
    pub scrim: f32,
    pub media: Media<'a>,
    /// Draw the chrome layer. False when nothing of it is visible.
    pub chrome: bool,
}

pub enum Media<'a> {
    None,
    /// One surface, or two to four compare panes.
    /// `prepare` has been called on each in this frame.
    Surfaces(&'a [Pane<'a>]),
    /// A picture on its way between the browser and the viewer.
    Flight(&'a MediaQuad),
}

/// A surface at its place in the window.
#[derive(Clone, Copy)]
pub struct Pane<'a> {
    /// Physical pixels of the window.
    pub area: Rect,
    pub surface: &'a dyn MediaSurface,
}

impl Compositor {
    pub const LAYER_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

    /// `format` is that of the swapchain, see `WindowSurface::format`. The library must have the
    /// shaders of [`crate::add_shaders`]. Works on any thread.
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
        let layer_module = shaders.module(device, "layer")?;
        let media_module = shaders.module(device, "media")?;
        let group = |label, entries: &[wgpu::BindingType]| {
            let entries: Vec<_> = (0..)
                .zip(entries)
                .map(|(binding, &ty)| wgpu::BindGroupLayoutEntry {
                    binding,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty,
                    count: None,
                })
                .collect();
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries: &entries,
            })
        };
        let uniform = |size: usize| wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: wgpu::BufferSize::new(size as u64),
        };
        let texture = |filterable| wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        };
        let sampler = wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering);
        let display_layout = group("display", &[uniform(DisplayTransform::UNIFORM_BYTES)]);
        let layer_group = group("layer", &[uniform(LAYER_BYTES), texture(false)]);
        let media_group = group(
            "media",
            &[uniform(MEDIA_BYTES), texture(true), texture(true), sampler],
        );
        let pipeline = |label, module, group| {
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &[Some(&display_layout), Some(group)],
                immediate_size: 0,
            });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module,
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
                    module,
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
            })
        };
        let display = uniform_buffer(gpu, "display", DisplayTransform::UNIFORM_BYTES);
        let scrim = uniform_buffer(gpu, "scrim", LAYER_BYTES);
        // The fill has no picture, but its bind group needs one.
        let blank = window_texture(gpu, "blank", [1, 1]);
        Ok(Self {
            size: [0; 2],
            scale: 1.0,
            layers: [None, None],
            layer_pipeline: pipeline("layer", &layer_module, &layer_group),
            media_pipeline: pipeline("media", &media_module, &media_group),
            media: uniform_buffer(gpu, "media", MEDIA_BYTES),
            linear: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("linear"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                ..Default::default()
            }),
            display_group: device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("display"),
                layout: &display_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: display.as_entire_binding(),
                }],
            }),
            scrim_group: layer_bind_group(gpu, &layer_group, &scrim, &blank),
            display,
            scrim,
            layer_group,
            media_group,
        })
    }

    /// Size of the window in physical pixels. Returns true when the layers have lost their contents
    /// and have to be painted again.
    pub fn resize(&mut self, gpu: &GpuContext, size: [u32; 2]) -> bool {
        let size = size.map(|side| side.min(gpu.caps.max_texture_2d));
        if self.size == size {
            return false;
        }
        self.size = size;
        self.layers = [None, None];
        true
    }

    /// Physical pixels per logical pixel, handed to the surfaces as [`DrawCx::scale`]. 1 at first.
    pub fn set_scale(&mut self, scale: f32) {
        self.scale = scale;
    }

    /// The target for egui. Makes the texture when it does not exist, with undefined contents.
    /// `None` while the window has no area.
    pub fn layer(&mut self, gpu: &GpuContext, layer: Layer) -> Option<wgpu::TextureView> {
        if self.size.contains(&0) {
            return None;
        }
        let slot = &mut self.layers[layer as usize];
        if slot.is_none() {
            let created = gpu.checked(|| {
                let view = window_texture(gpu, "layer", self.size);
                let draw = uniform_buffer(gpu, "layer", LAYER_BYTES);
                let group = layer_bind_group(gpu, &self.layer_group, &draw, &view);
                LayerTexture { view, draw, group }
            });
            match created {
                Ok(created) => *slot = Some(created),
                Err(error) => tracing::error!(%error, ?layer, "cannot make a layer"),
            }
        }
        slot.as_ref().map(|texture| texture.view.clone())
    }

    /// Frees the texture of a layer that has not been visible for 5 seconds.
    pub fn release(&mut self, layer: Layer) {
        self.layers[layer as usize] = None;
    }

    /// Records the final pass into `target`, which it clears. A layer without a texture is left
    /// out. The caller submits the encoder and presents.
    ///
    /// Once per submit: a second call before it would change the uniforms of the first.
    pub fn render(
        &mut self,
        gpu: &GpuContext,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        display: &DisplayTransform,
        scene: &Scene<'_>,
    ) {
        let size = [target.texture().width(), target.texture().height()];
        write(gpu, &self.display, &display.uniform());
        let canvas = display.encode_srgb8(scene.canvas);
        let layer = |layer: Layer, visible: bool| {
            let texture = self.layers[layer as usize].as_ref().filter(|_| visible)?;
            let kind = u32::from(*display != DisplayTransform::SRGB);
            write(gpu, &texture.draw, &layer_words([0.0; 4], kind));
            Some(&texture.group)
        };
        let browser = layer(Layer::Browser, scene.browser);
        let chrome = layer(Layer::Chrome, scene.chrome);
        let scrim = (browser.is_some() && scene.scrim > 0.0).then(|| {
            let color = canvas.map(|c| c * scene.scrim.min(1.0));
            write(gpu, &self.scrim, &layer_words(color, 2));
            &self.scrim_group
        });
        let flight = match scene.media {
            Media::Flight(quad) => self.flight(gpu, quad, size),
            _ => None,
        };

        let [r, g, b, a] = canvas.map(f64::from);
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("final"),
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
        for group in [browser, scrim].into_iter().flatten() {
            self.draw(&mut pass, &self.layer_pipeline, group);
        }
        if let Some(group) = &flight {
            self.draw(&mut pass, &self.media_pipeline, group);
        }
        if let Media::Surfaces(panes) = scene.media {
            for pane in panes {
                let Some([x, y, width, height]) = scissor(pane.area, size) else {
                    continue;
                };
                pass.set_scissor_rect(x, y, width, height);
                let cx = DrawCx {
                    gpu,
                    viewport: pane.area,
                    target: size,
                    scale: self.scale,
                    display,
                    canvas: scene.canvas,
                };
                pane.surface.draw(&mut pass, &cx);
            }
            pass.set_scissor_rect(0, 0, size[0], size[1]);
        }
        if let Some(group) = chrome {
            self.draw(&mut pass, &self.layer_pipeline, group);
        }
    }

    fn draw(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        pipeline: &wgpu::RenderPipeline,
        group: &wgpu::BindGroup,
    ) {
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &self.display_group, &[]);
        pass.set_bind_group(1, group, &[]);
        pass.draw(0..4, 0..1);
    }

    fn flight(
        &self,
        gpu: &GpuContext,
        quad: &MediaQuad,
        target: [u32; 2],
    ) -> Option<wgpu::BindGroup> {
        if quad.frame.generation != gpu.generation {
            return None;
        }
        let next = quad.next.as_ref().map(|(frame, amount)| (frame, *amount));
        let next = next.filter(|(frame, _)| frame.generation == gpu.generation);
        let words = media_words(quad, next, target)?;
        write(gpu, &self.media, &words);
        let second = next.map_or(&quad.frame, |(frame, _)| frame);
        Some(gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("media"),
            layout: &self.media_group,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.media.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&quad.frame.view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&second.view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&self.linear),
                },
            ],
        }))
    }
}

fn layer_words(color: [f32; 4], kind: u32) -> [u32; LAYER_BYTES / 4] {
    UniformWords::new().floats(&color).int(kind).finish()
}

fn write(gpu: &GpuContext, buffer: &wgpu::Buffer, words: &[u32]) {
    gpu.queue
        .write_buffer(buffer, 0, bytemuck::cast_slice(words));
}

pub(crate) fn uniform_buffer(gpu: &GpuContext, label: &str, size: usize) -> wgpu::Buffer {
    gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: size as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn window_texture(gpu: &GpuContext, label: &str, [width, height]: [u32; 2]) -> wgpu::TextureView {
    let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: Compositor::LAYER_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    texture.create_view(&wgpu::TextureViewDescriptor::default())
}

fn layer_bind_group(
    gpu: &GpuContext,
    layout: &wgpu::BindGroupLayout,
    draw: &wgpu::Buffer,
    view: &wgpu::TextureView,
) -> wgpu::BindGroup {
    gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("layer"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: draw.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(view),
            },
        ],
    })
}

/// The whole pixels that `area` touches inside the target.
pub(crate) fn scissor(area: Rect, target: [u32; 2]) -> Option<[u32; 4]> {
    let axis = |start: f32, length: f32, side: u32| {
        let first = start.floor().clamp(0.0, side as f32) as u32;
        let end = (start + length).ceil().clamp(0.0, side as f32) as u32;
        (end > first).then_some((first, end - first))
    };
    let (x, width) = axis(area.x, area.width, target[0])?;
    let (y, height) = axis(area.y, area.height, target[1])?;
    Some([x, y, width, height])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pane_never_leaves_the_target() {
        let pane = |x, y, width, height| scissor(Rect::new(x, y, width, height), [100, 50]);
        assert_eq!(pane(10.5, 0.0, 20.0, 50.0), Some([10, 0, 21, 50]));
        assert_eq!(pane(-5.0, 40.0, 500.0, 20.0), Some([0, 40, 100, 10]));
        assert_eq!(pane(100.0, 0.0, 10.0, 10.0), None);
        assert_eq!(pane(10.0, 10.0, 0.0, 10.0), None);
        assert_eq!(pane(f32::NAN, 0.0, 10.0, 10.0), None);
    }
}
