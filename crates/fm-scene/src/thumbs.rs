//! Many thumbnails at once, for grid, list and filmstrip.

use std::collections::{BTreeMap, HashMap};
use std::ops::Range;

use fm_core::SurfaceKey;
use fm_gpu::{
    GpuContext, PipelineError, Rect, ShaderError, ShaderLibrary, TexturePool, ThumbLayer, wgpu,
};

use crate::Compositor;
use crate::compositor::{scissor, uniform_buffer};

/// One cell with a picture. Plain data: the grid builds the visible ones anew for each frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThumbQuad {
    /// From `ThumbState::Ready`, or a tiny picture that waits for it. `None` draws the placeholder.
    pub key: Option<SurfaceKey>,
    /// Area for the picture in physical pixels of the window. A key of `SurfaceStage::Tiny` fills
    /// all of it, so there it has to have the shape of the picture.
    pub cell: Rect,
    pub fit: ThumbFit,
    /// Of the corners, in physical pixels.
    pub radius: f32,
    /// 0 to 1. 0 leaves the cell out, for example while its picture is in a flight.
    pub opacity: f32,
    /// sRGB with straight alpha. Fills the cell until the picture is there.
    pub placeholder: [u8; 4],
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ThumbFit {
    /// The whole picture, centred in the cell. Small pictures are not enlarged.
    #[default]
    Contain,
    /// Fills the cell and cuts off the rest.
    Cover,
}

/// Draws thumbnails into [`crate::Layer::Browser`]. One per window, dropped after a device loss.
pub struct ThumbPainter {
    pipeline: wgpu::RenderPipeline,
    group: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    /// Page of the cells that have no picture yet.
    blank: Page,
    /// The texture of `blank`.
    nothing: wgpu::TextureView,
    /// By `ThumbLayer::page_id`.
    pages: HashMap<u64, Page>,
    instances: Option<wgpu::Buffer>,
}

/// Thumbnails that are ready to be drawn inside of a pass, for a panel over the picture.
pub struct ThumbDraw {
    pipeline: wgpu::RenderPipeline,
    instances: wgpu::Buffer,
    draws: Vec<(wgpu::BindGroup, Range<u32>)>,
}

struct Page {
    uniform: wgpu::Buffer,
    group: wgpu::BindGroup,
    edge: u32,
}

/// `Thumb` in `thumb.wgsl`.
type Instance = [f32; 16];

/// Size of `ThumbTarget` in `thumb.wgsl`.
const TARGET_BYTES: usize = 16;

impl ThumbPainter {
    /// The library must have the shaders of [`crate::add_shaders`]. Works on any thread.
    pub fn new(gpu: &GpuContext, shaders: &ShaderLibrary) -> Result<Self, PipelineError> {
        gpu.checked(|| Self::create(gpu, shaders))
            .map_err(|e| PipelineError::Gpu(e.to_string()))?
            .map_err(PipelineError::Shader)
    }

    fn create(gpu: &GpuContext, shaders: &ShaderLibrary) -> Result<Self, ShaderError> {
        let device = &gpu.device;
        let module = shaders.module(device, "thumb")?;
        let types = [
            wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: wgpu::BufferSize::new(TARGET_BYTES as u64),
            },
            wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2Array,
                multisampled: false,
            },
            wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        ];
        let entries: Vec<_> = (0..)
            .zip(types)
            .map(|(binding, ty)| wgpu::BindGroupLayoutEntry {
                binding,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty,
                count: None,
            })
            .collect();
        let group = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("thumb"),
            entries: &entries,
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("thumb"),
            bind_group_layouts: &[Some(&group)],
            immediate_size: 0,
        });
        let attributes: [_; 4] = std::array::from_fn(|index| wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x4,
            offset: index as u64 * 16,
            shader_location: index as u32,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("thumb"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: size_of::<Instance>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &attributes,
                })],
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
                    format: Compositor::LAYER_FORMAT,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("thumb"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("no thumbnail"),
            size: wgpu::Extent3d::default(),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        Ok(Self {
            blank: Page::new(gpu, &group, &sampler, &view, 1),
            pipeline,
            group,
            sampler,
            nothing: view,
            pages: HashMap::new(),
            instances: None,
        })
    }

    /// Draws one pixel from each kind of page and throws it away. Some drivers finish a shader only
    /// when they see the format of its texture, 200 ms on a software adapter, and the first folder
    /// would wait for that. Works on any thread, and errors only cost the time that it saves.
    pub fn warm_up(&self, gpu: &GpuContext) {
        let drawn = gpu.checked(|| self.draw_nothing(gpu));
        if let Err(error) = drawn {
            tracing::debug!(%error, "cannot warm up the thumbnails");
        }
    }

    fn draw_nothing(&self, gpu: &GpuContext) {
        let device = &gpu.device;
        let texture = |format, edge, layers, usage| {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("warm up"),
                size: wgpu::Extent3d {
                    width: edge,
                    height: edge,
                    depth_or_array_layers: layers,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            });
            texture.create_view(&wgpu::TextureViewDescriptor {
                dimension: (layers > 1).then_some(wgpu::TextureViewDimension::D2Array),
                ..Default::default()
            })
        };
        let target = texture(
            Compositor::LAYER_FORMAT,
            4,
            1,
            wgpu::TextureUsages::RENDER_ATTACHMENT,
        );
        let blocks = wgpu::Features::TEXTURE_COMPRESSION_BC;
        let kinds: &[_] = if device.features().contains(blocks) {
            &[
                (wgpu::TextureFormat::Bc7RgbaUnormSrgb, 160),
                (wgpu::TextureFormat::Bc1RgbaUnormSrgb, 32),
            ]
        } else {
            &[(wgpu::TextureFormat::Rgba8UnormSrgb, 160)]
        };
        let all = Rect {
            x: 0.0,
            y: 0.0,
            width: 4.0,
            height: 4.0,
        };
        let quad = ThumbQuad {
            key: None,
            cell: all,
            fit: ThumbFit::Contain,
            radius: 1.0,
            opacity: 1.0,
            placeholder: [0; 4],
        };
        let instance = quad.instance(all, [0.0, 0.0, 4.0, 4.0], 0.0, 1.0);
        let instances = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("warm up"),
            size: size_of::<Instance>() as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        gpu.queue
            .write_buffer(&instances, 0, bytemuck::cast_slice(&instance));
        let pages = kinds.iter().map(|(format, edge)| {
            let view = texture(*format, *edge, 2, wgpu::TextureUsages::TEXTURE_BINDING);
            let page = Page::new(gpu, &self.group, &self.sampler, &view, *edge);
            let words = [4.0_f32, 4.0, *edge as f32, 0.0];
            gpu.queue
                .write_buffer(&page.uniform, 0, bytemuck::cast_slice(&words));
            (page.group, 0..1)
        });
        let draw = ThumbDraw {
            pipeline: self.pipeline.clone(),
            instances,
            draws: pages.collect(),
        };
        let mut encoder = device.create_command_encoder(&Default::default());
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("warm up"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        draw.record(&mut pass);
        drop(pass);
        gpu.queue.submit([encoder.finish()]);
    }

    /// A second one with buffers of its own, since one can draw only once per submit.
    pub fn another(&self, gpu: &GpuContext) -> Self {
        Self {
            pipeline: self.pipeline.clone(),
            group: self.group.clone(),
            sampler: self.sampler.clone(),
            blank: Page::new(gpu, &self.group, &self.sampler, &self.nothing, 1),
            nothing: self.nothing.clone(),
            pages: HashMap::new(),
            instances: None,
        }
    }

    /// Records one pass into `target`, the view that `Compositor::layer` gives for the browser
    /// layer. egui then paints over it with `LoadOp::Load`. Once per submit.
    ///
    /// `clear` is the sRGB colour behind everything, `None` keeps what is there. Nothing is drawn
    /// outside of `clip`. Pass only the cells on screen.
    ///
    /// Returns how many cells have a key whose texture is not there yet. Then draw again when
    /// [`TexturePool::thumb_revision`] has changed.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        gpu: &GpuContext,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        pool: &TexturePool,
        clear: Option<[u8; 3]>,
        clip: Rect,
        quads: &[ThumbQuad],
    ) -> usize {
        let size = [target.texture().width(), target.texture().height()];
        let (draw, missing) = self.prepare(gpu, size, pool, quads);
        let load = clear.map_or(wgpu::LoadOp::Load, |color| {
            let [r, g, b] = color.map(|value| f64::from(value) / 255.0);
            wgpu::LoadOp::Clear(wgpu::Color { r, g, b, a: 1.0 })
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("thumbs"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        if let Some([x, y, width, height]) = scissor(clip, size) {
            pass.set_scissor_rect(x, y, width, height);
            draw.record(&mut pass);
        }
        missing
    }

    /// The same for a pass that someone else begins, on a target of `size` with the viewport over
    /// all of it. The result is valid until the next call.
    pub fn prepare(
        &mut self,
        gpu: &GpuContext,
        size: [u32; 2],
        pool: &TexturePool,
        quads: &[ThumbQuad],
    ) -> (ThumbDraw, usize) {
        let layers = pool.thumb_layers(quads.iter().map(|quad| quad.key));
        let mut missing = 0;
        let mut plates: Vec<Instance> = Vec::new();
        let mut pages: BTreeMap<u64, (ThumbLayer, Vec<Instance>)> = BTreeMap::new();
        for (quad, layer) in quads.iter().zip(layers) {
            missing += usize::from(quad.key.is_some() && layer.is_none());
            // Not a number is no area either.
            if !(quad.opacity > 0.0 && quad.cell.width > 0.0 && quad.cell.height > 0.0) {
                continue;
            }
            match layer {
                Some(layer) => {
                    let instance = quad.picture(&layer);
                    let (_, instances) = pages
                        .entry(layer.page_id)
                        .or_insert_with(|| (layer, Vec::new()));
                    instances.push(instance);
                }
                None if quad.placeholder[3] > 0 => plates.push(quad.plate()),
                None => {}
            }
        }

        self.pages.retain(|id, _| pages.contains_key(id));
        for (id, (layer, _)) in &pages {
            self.pages.entry(*id).or_insert_with(|| {
                Page::new(gpu, &self.group, &self.sampler, &layer.page, layer.edge)
            });
        }
        let mut all = plates;
        let mut draws = vec![(&self.blank, 0..all.len() as u32)];
        for (id, (_, instances)) in pages {
            let first = all.len() as u32;
            all.extend(instances);
            draws.extend(
                self.pages
                    .get(&id)
                    .map(|page| (page, first..all.len() as u32)),
            );
        }
        for (page, _) in &draws {
            let words = [size[0] as f32, size[1] as f32, page.edge as f32, 0.0];
            gpu.queue
                .write_buffer(&page.uniform, 0, bytemuck::cast_slice(&words));
        }
        let bytes: &[u8] = bytemuck::cast_slice(&all);
        let large_enough = |buffer: &&wgpu::Buffer| buffer.size() >= bytes.len() as u64;
        let buffer = match self.instances.as_ref().filter(large_enough) {
            Some(buffer) => buffer.clone(),
            None => gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("thumbs"),
                size: (bytes.len() as u64).next_power_of_two().max(4096),
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
        };
        if !bytes.is_empty() {
            gpu.queue.write_buffer(&buffer, 0, bytes);
        }

        let draws = draws
            .into_iter()
            .filter(|(_, instances)| !instances.is_empty())
            .map(|(page, instances)| (page.group.clone(), instances))
            .collect();
        self.instances = Some(buffer.clone());
        let draw = ThumbDraw {
            pipeline: self.pipeline.clone(),
            instances: buffer,
            draws,
        };
        (draw, missing)
    }
}

impl ThumbDraw {
    pub fn record(&self, pass: &mut wgpu::RenderPass<'_>) {
        if self.draws.is_empty() {
            return;
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_vertex_buffer(0, self.instances.slice(..));
        for (group, instances) in &self.draws {
            pass.set_bind_group(0, group, &[]);
            pass.draw(0..4, instances.clone());
        }
    }
}

impl Page {
    fn new(
        gpu: &GpuContext,
        layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        view: &wgpu::TextureView,
        edge: u32,
    ) -> Self {
        let uniform = uniform_buffer(gpu, "thumb", TARGET_BYTES);
        let group = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("thumb"),
            layout,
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
        });
        Self {
            uniform,
            group,
            edge,
        }
    }
}

impl ThumbQuad {
    fn picture(&self, layer: &ThumbLayer) -> Instance {
        let dst = if layer.is_tiny {
            self.cell
        } else {
            thumb_rect(self.cell, layer.size, layer.edge, self.fit)
        };
        let [width, height] = layer.size.map(|side| side as f32);
        // The largest part of the picture with the shape of the area.
        let scale = (width / dst.width).min(height / dst.height);
        let shown = match self.fit {
            // The grid has given it the shape of the picture.
            _ if layer.is_tiny => [width, height],
            ThumbFit::Contain => [width, height],
            ThumbFit::Cover => [dst.width * scale, dst.height * scale],
        };
        let [left, top] = [(width - shown[0]) / 2.0, (height - shown[1]) / 2.0];
        self.instance(
            dst,
            [left, top, left + shown[0], top + shown[1]],
            layer.layer as f32,
            1.0,
        )
    }

    fn plate(&self) -> Instance {
        self.instance(self.cell, [0.0; 4], 0.0, 0.0)
    }

    fn instance(&self, dst: Rect, uv: [f32; 4], layer: f32, kind: f32) -> Instance {
        let [r, g, b, a] = self.placeholder.map(|value| f32::from(value) / 255.0);
        let radius = self.radius.min(dst.width.min(dst.height) / 2.0);
        [
            dst.x,
            dst.y,
            dst.x + dst.width,
            dst.y + dst.height,
            uv[0],
            uv[1],
            uv[2],
            uv[3],
            r,
            g,
            b,
            a,
            layer,
            radius,
            self.opacity.min(1.0),
            kind,
        ]
    }
}

/// Where a picture of `size` texels lies inside its cell. The start and the end of a morph.
/// `bucket` is the edge of the thumbnail that was asked for.
pub fn thumb_rect(cell: Rect, size: [u32; 2], bucket: u32, fit: ThumbFit) -> Rect {
    if fit == ThumbFit::Cover {
        return cell;
    }
    let [width, height] = size.map(|side| side.max(1) as f32);
    let mut scale = (cell.width / width).min(cell.height / height);
    if size[0].max(size[1]) < bucket {
        scale = scale.min(1.0);
    }
    let (width, height) = (width * scale, height * scale);
    Rect::new(
        (cell.x + (cell.width - width) / 2.0).round(),
        (cell.y + (cell.height - height) / 2.0).round(),
        width.round().max(1.0),
        height.round().max(1.0),
    )
}
