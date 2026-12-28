use fm_3d::RenderError;
use fm_gpu::{GpuContext, ShaderLibrary, wgpu};

/// Bytes of `Frame` in the shader.
pub(crate) const FRAME_BYTES: u64 = 112;

/// The pipeline for all splats on one device.
pub struct Renderer {
    /// See [`GpuContext::generation`].
    pub generation: u64,
    /// Of the picture. The colours of many weak splats need more than 8 bits, where that is there.
    pub(crate) format: wgpu::TextureFormat,
    pub(crate) frame_layout: wgpu::BindGroupLayout,
    pub(crate) splats_layout: wgpu::BindGroupLayout,
    pub(crate) pipeline: wgpu::RenderPipeline,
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
        let module = library.module(device, "splat")?;
        let format = picture_format(gpu);
        let layout = |label, entries: &[wgpu::BindGroupLayoutEntry]| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries,
            })
        };
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::VERTEX,
            ty,
            count: None,
        };
        let frame_layout = layout(
            "splat frame",
            &[entry(
                0,
                wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: std::num::NonZero::new(FRAME_BYTES),
                },
            )],
        );
        // Not every adapter lets a vertex shader read a storage buffer. All of them have textures.
        let texture = wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Uint,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        };
        let splats_layout = layout("splats", &[entry(0, texture), entry(1, texture)]);
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("splats"),
            bind_group_layouts: &[Some(&frame_layout), Some(&splats_layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("splats"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: 4,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &wgpu::vertex_attr_array![0 => Uint32],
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
                    format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        Ok(Self {
            generation: gpu.generation,
            format,
            frame_layout,
            splats_layout,
            pipeline,
        })
    }
}

fn picture_format(gpu: &GpuContext) -> wgpu::TextureFormat {
    let fine = wgpu::TextureFormat::Rgba16Float;
    let features = gpu.adapter.get_texture_format_features(fine);
    let blends = features
        .flags
        .contains(wgpu::TextureFormatFeatureFlags::BLENDABLE);
    let usages = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
    if blends && features.allowed_usages.contains(usages) {
        fine
    } else {
        wgpu::TextureFormat::Rgba8Unorm
    }
}

#[cfg(test)]
mod tests {
    use fm_gpu::wgpu::naga;

    use super::*;

    #[test]
    fn the_shader_is_valid_and_has_the_expected_size() {
        let mut library = ShaderLibrary::new();
        crate::add_shaders(&mut library);
        library.validate("splat").unwrap();
        let module = naga::front::wgsl::parse_str(&library.assemble("splat").unwrap()).unwrap();
        let mut types = module.types.iter();
        let found = types.find(|(_, found)| found.name.as_deref() == Some("Frame"));
        let naga::TypeInner::Struct { span, .. } = found.unwrap().1.inner else {
            panic!("Frame is no struct")
        };
        assert_eq!(u64::from(span), FRAME_BYTES);
    }
}
