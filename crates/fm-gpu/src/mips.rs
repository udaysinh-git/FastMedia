use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use crate::{GpuContext, ShaderLibrary};

/// One pipeline per texture format, compiled when it is first needed.
#[derive(Default)]
pub struct MipPipelines(Mutex<HashMap<wgpu::TextureFormat, wgpu::RenderPipeline>>);

/// Levels down to a single texel.
pub fn level_count(width: u32, height: u32) -> u32 {
    width.max(height).max(1).ilog2() + 1
}

impl MipPipelines {
    /// Compiling takes a while, so this is for decode threads. The lock is held, since a second
    /// thread would only compile the same pipeline again.
    pub fn pipeline(
        &self,
        gpu: &GpuContext,
        format: wgpu::TextureFormat,
    ) -> Result<wgpu::RenderPipeline, String> {
        let mut pipelines = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(pipeline) = pipelines.get(&format) {
            return Ok(pipeline.clone());
        }
        let pipeline = gpu
            .checked(|| create(gpu, format))
            .map_err(|e| e.to_string())??;
        pipelines.insert(format, pipeline.clone());
        Ok(pipeline)
    }
}

/// Records one draw for each level of `texture` below the first.
pub fn record(
    gpu: &GpuContext,
    encoder: &mut wgpu::CommandEncoder,
    pipeline: &wgpu::RenderPipeline,
    texture: &wgpu::Texture,
) {
    let sampler = gpu.device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("mips"),
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });
    let level = |base_mip_level| {
        texture.create_view(&wgpu::TextureViewDescriptor {
            label: Some("mip"),
            base_mip_level,
            mip_level_count: Some(1),
            ..Default::default()
        })
    };
    let mut larger = level(0);
    for smaller in (1..texture.mip_level_count()).map(level) {
        let group = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("mip"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&larger),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("mip"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &smaller,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.draw(0..4, 0..1);
        drop(pass);
        larger = smaller;
    }
}

fn create(gpu: &GpuContext, format: wgpu::TextureFormat) -> Result<wgpu::RenderPipeline, String> {
    let module = ShaderLibrary::new()
        .module(&gpu.device, "mips")
        .map_err(|e| e.to_string())?;
    let descriptor = wgpu::RenderPipelineDescriptor {
        label: Some("mips"),
        layout: None,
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
            targets: &[Some(format.into())],
        }),
        multiview_mask: None,
        cache: None,
    };
    Ok(gpu.device.create_render_pipeline(&descriptor))
}
