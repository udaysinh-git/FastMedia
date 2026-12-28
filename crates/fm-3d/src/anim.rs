//! A model at one moment of a clip, on the GPU. Places and bent vertices are written into buffers
//! that belong to one surface, so everybody else sees the model as it was read.

use std::collections::HashMap;
use std::sync::Arc;

use fm_gpu::{GpuContext, wgpu};
use fm_model::{Pose, Scene};

use crate::model::{GpuModel, buffer, place_bytes, place_group, set_vertices, vertex_bytes};
use crate::renderer::RenderError;

/// A scene and where its parts are now.
#[derive(Clone)]
pub struct Posed {
    pub scene: Arc<Scene>,
    pub pose: Arc<Pose>,
}

pub(crate) struct Moved {
    places: wgpu::Buffer,
    pub group: wgpu::BindGroup,
    /// By node and mesh. The bytes are kept, since only a part of them changes.
    bent: HashMap<(usize, usize), (wgpu::Buffer, Vec<u8>)>,
}

impl Moved {
    pub fn new(gpu: &GpuContext, model: &GpuModel, posed: &Posed) -> Result<Self, RenderError> {
        let (scene, pose) = (&posed.scene, &posed.pose);
        let usage = wgpu::BufferUsages::COPY_DST;
        let bytes = place_bytes(pose.places.iter(), model.stride);
        let uniform = wgpu::BufferUsages::UNIFORM | usage;
        let places = buffer(gpu, "moved places", &bytes, uniform)?;
        let group = place_group(gpu, &model.renderer, &places);
        let mut bent = HashMap::new();
        for one in &pose.bent {
            let Some(mesh) = scene.meshes.get(one.mesh) else {
                continue;
            };
            let mut bytes = vertex_bytes(mesh);
            set_vertices(&mut bytes, &one.positions, &one.normals);
            let vertex = wgpu::BufferUsages::VERTEX | usage;
            let vertices = buffer(gpu, "moved vertices", &bytes, vertex)?;
            bent.insert((one.node, one.mesh), (vertices, bytes));
        }
        Ok(Self {
            places,
            group,
            bent,
        })
    }

    /// Another moment of the same scene.
    pub fn write(&mut self, gpu: &GpuContext, model: &GpuModel, pose: &Pose) {
        let bytes = place_bytes(pose.places.iter(), model.stride);
        gpu.queue.write_buffer(&self.places, 0, &bytes);
        for one in &pose.bent {
            if let Some((buffer, bytes)) = self.bent.get_mut(&(one.node, one.mesh)) {
                set_vertices(bytes, &one.positions, &one.normals);
                gpu.queue.write_buffer(buffer, 0, bytes);
            }
        }
    }

    pub fn vertices(&self, node: usize, mesh: usize) -> Option<&wgpu::Buffer> {
        self.bent.get(&(node, mesh)).map(|(buffer, _)| buffer)
    }
}
