use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use fm_gpu::{GpuContext, ShaderError, ShaderLibrary, wgpu};

use crate::model::VERTEX_BYTES;

pub(crate) const COLOR: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
pub(crate) const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
/// Bytes of `Frame`, `Place` and `Material` in the shader.
pub(crate) const FRAME_BYTES: u64 = 288;
pub(crate) const PLACE_BYTES: u64 = 112;
pub(crate) const MATERIAL_BYTES: u64 = 96;

#[derive(Debug, thiserror::Error)]
pub enum RenderError {
    #[error(transparent)]
    Shader(#[from] ShaderError),
    #[error("the GPU refused the model: {0}")]
    Gpu(#[from] wgpu::Error),
    #[error("a part of the model needs {needed} bytes, the GPU allows {allowed}")]
    TooLarge { needed: u64, allowed: u64 },
    #[error("the GPU did not give the picture back: {0}")]
    NoAnswer(String),
    #[error("cancelled")]
    Cancelled,
}

/// Which pipeline a draw needs. Each one is compiled for the first model that uses it.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum Kind {
    Faces {
        blend: bool,
        double_sided: bool,
        /// The place turns the triangles inside out.
        mirrored: bool,
    },
    Wire,
    Lines,
    Points,
    Grid,
}

/// Pipelines and layouts for all models on one device.
pub struct Renderer {
    /// See [`GpuContext::generation`].
    pub generation: u64,
    pub(crate) samples: u32,
    pub(crate) frame_layout: wgpu::BindGroupLayout,
    pub(crate) place_layout: wgpu::BindGroupLayout,
    pub(crate) material_layout: wgpu::BindGroupLayout,
    module: wgpu::ShaderModule,
    model_layout: wgpu::PipelineLayout,
    grid_layout: wgpu::PipelineLayout,
    pipelines: Mutex<HashMap<Kind, wgpu::RenderPipeline>>,
}

impl Renderer {
    /// Compiles the shader. Slow, so not for the interface thread.
    pub fn new(gpu: &GpuContext) -> Result<Self, RenderError> {
        let mut library = ShaderLibrary::new();
        crate::add_shaders(&mut library);
        gpu.checked(|| Self::create(gpu, &library))?
    }

    fn create(gpu: &GpuContext, library: &ShaderLibrary) -> Result<Self, RenderError> {
        let device = &gpu.device;
        let module = library.module(device, "model")?;
        let both = wgpu::ShaderStages::VERTEX_FRAGMENT;
        let uniform = |binding, visibility, size, has_dynamic_offset| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset,
                min_binding_size: std::num::NonZero::new(size),
            },
            count: None,
        };
        let layout = |label, entries: &[wgpu::BindGroupLayoutEntry]| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries,
            })
        };
        let frame_layout = layout("model frame", &[uniform(0, both, FRAME_BYTES, false)]);
        let place_layout = layout(
            "model place",
            &[uniform(0, wgpu::ShaderStages::VERTEX, PLACE_BYTES, true)],
        );
        let mut entries = vec![uniform(0, both, MATERIAL_BYTES, false)];
        for map in 0..5 {
            let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
                binding,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty,
                count: None,
            };
            entries.push(entry(
                map * 2 + 1,
                wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
            ));
            entries.push(entry(
                map * 2 + 2,
                wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            ));
        }
        let material_layout = layout("model material", &entries);
        let pipeline_layout = |label, groups: &[Option<&wgpu::BindGroupLayout>]| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: groups,
                immediate_size: 0,
            })
        };
        let model_layout = pipeline_layout(
            "model",
            &[
                Some(&frame_layout),
                Some(&place_layout),
                Some(&material_layout),
            ],
        );
        let grid_layout = pipeline_layout("model grid", &[Some(&frame_layout)]);
        let supports = |format: wgpu::TextureFormat| {
            let features = gpu.adapter.get_texture_format_features(format);
            features.flags.sample_count_supported(4)
        };
        Ok(Self {
            generation: gpu.generation,
            samples: if supports(COLOR) && supports(DEPTH) {
                4
            } else {
                1
            },
            frame_layout,
            place_layout,
            material_layout,
            module,
            model_layout,
            grid_layout,
            pipelines: Mutex::default(),
        })
    }

    /// The lock is held while it compiles, since a second thread would only do the same.
    pub(crate) fn pipeline(&self, gpu: &GpuContext, kind: Kind) -> wgpu::RenderPipeline {
        let mut pipelines = self
            .pipelines
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let known = pipelines.entry(kind);
        known.or_insert_with(|| self.compile(gpu, kind)).clone()
    }

    fn compile(&self, gpu: &GpuContext, kind: Kind) -> wgpu::RenderPipeline {
        let attributes = wgpu::vertex_attr_array![
            0 => Float32x3, 1 => Snorm16x4, 2 => Float32x4, 3 => Unorm16x4
        ];
        let step_mode = match kind {
            Kind::Points => wgpu::VertexStepMode::Instance,
            _ => wgpu::VertexStepMode::Vertex,
        };
        let vertices = [Some(wgpu::VertexBufferLayout {
            array_stride: VERTEX_BYTES as u64,
            step_mode,
            attributes: &attributes,
        })];
        let (vertex, fragment) = match kind {
            Kind::Faces { .. } => ("vs_main", "fs_main"),
            Kind::Wire => ("vs_wire", "fs_wire"),
            Kind::Lines => ("vs_main", "fs_plain"),
            Kind::Points => ("vs_point", "fs_plain"),
            Kind::Grid => ("vs_grid", "fs_grid"),
        };
        let blends = matches!(kind, Kind::Grid | Kind::Faces { blend: true, .. });
        let (front_face, cull_mode) = match kind {
            Kind::Faces {
                double_sided,
                mirrored,
                ..
            } => (
                if mirrored {
                    wgpu::FrontFace::Cw
                } else {
                    wgpu::FrontFace::Ccw
                },
                (!double_sided).then_some(wgpu::Face::Back),
            ),
            _ => (wgpu::FrontFace::Ccw, None),
        };
        let topology = match kind {
            Kind::Faces { .. } | Kind::Wire => wgpu::PrimitiveTopology::TriangleList,
            Kind::Lines => wgpu::PrimitiveTopology::LineList,
            Kind::Points | Kind::Grid => wgpu::PrimitiveTopology::TriangleStrip,
        };
        gpu.device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(vertex),
                layout: Some(match kind {
                    Kind::Grid => &self.grid_layout,
                    _ => &self.model_layout,
                }),
                vertex: wgpu::VertexState {
                    module: &self.module,
                    entry_point: Some(vertex),
                    compilation_options: Default::default(),
                    buffers: if kind == Kind::Grid { &[] } else { &vertices },
                },
                primitive: wgpu::PrimitiveState {
                    topology,
                    front_face,
                    cull_mode,
                    polygon_mode: match kind {
                        Kind::Wire => wgpu::PolygonMode::Line,
                        _ => wgpu::PolygonMode::Fill,
                    },
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH,
                    depth_write_enabled: Some(!blends),
                    depth_compare: Some(wgpu::CompareFunction::GreaterEqual),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: self.samples,
                    ..Default::default()
                },
                fragment: Some(wgpu::FragmentState {
                    module: &self.module,
                    entry_point: Some(fragment),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: COLOR,
                        blend: blends.then_some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
    }
}

#[cfg(test)]
mod tests {
    use fm_gpu::wgpu::naga;

    use super::*;

    #[test]
    fn the_shader_is_valid_and_has_the_expected_sizes() {
        let mut library = ShaderLibrary::new();
        crate::add_shaders(&mut library);
        library.validate("model").unwrap();
        let module = naga::front::wgsl::parse_str(&library.assemble("model").unwrap()).unwrap();
        for (name, bytes) in [
            ("Frame", FRAME_BYTES),
            ("Place", PLACE_BYTES),
            ("Material", MATERIAL_BYTES),
        ] {
            let mut types = module.types.iter();
            let found = types.find(|(_, found)| found.name.as_deref() == Some(name));
            let naga::TypeInner::Struct { span, .. } = found.unwrap().1.inner else {
                panic!("{name} is no struct")
            };
            assert_eq!(u64::from(span), bytes, "{name}");
        }
    }
}
