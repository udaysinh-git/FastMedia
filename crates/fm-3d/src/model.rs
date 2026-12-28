use std::collections::HashMap;
use std::sync::Arc;

use fm_core::Cancel;
use fm_gpu::{Claim, GpuContext, UniformWords, wgpu};
use fm_model::glam::{Mat3, Mat4, Vec3};
use fm_model::{AlphaMode, Material, Mesh, Scene, Texture, TextureRef, Topology, Wrap};
use wgpu::util::DeviceExt as _;

use crate::mips;
use crate::order::Triangles;
use crate::renderer::{Kind, MATERIAL_BYTES, PLACE_BYTES, RenderError, Renderer};

/// Position, normal, two texture coordinates and a colour.
pub(crate) const VERTEX_BYTES: usize = 12 + 8 + 16 + 8;

/// The buffers and textures of a scene on the GPU.
pub struct GpuModel {
    pub(crate) renderer: Arc<Renderer>,
    pub(crate) meshes: Vec<GpuMesh>,
    pub(crate) materials: Vec<wgpu::BindGroup>,
    pub(crate) places: wgpu::BindGroup,
    /// From one place to the next in their buffer.
    pub(crate) stride: u32,
    /// Opaque ones first, in the order of their pipelines.
    pub(crate) draws: Vec<Draw>,
    pub(crate) wire: Option<wgpu::RenderPipeline>,
    pub(crate) grid: wgpu::RenderPipeline,
    /// Side of the square that a point of a cloud covers, in units of the file.
    pub(crate) point: f32,
    /// What its buffers and textures take from the budget.
    _memory: Claim,
}

pub(crate) struct GpuMesh {
    pub vertices: wgpu::Buffer,
    /// Without one the vertices are points.
    pub indices: Option<wgpu::Buffer>,
    pub count: u32,
    /// For a transparent part, whose triangles are drawn from back to front.
    pub triangles: Option<Triangles>,
}

impl GpuMesh {
    fn bytes(&self) -> u64 {
        self.vertices.size() + self.indices.as_ref().map_or(0, wgpu::Buffer::size)
    }
}

pub(crate) struct Draw {
    pub pipeline: wgpu::RenderPipeline,
    pub node: usize,
    pub mesh: usize,
    pub material: usize,
    /// Offset into the buffer of the places.
    pub place: u32,
    pub world: Mat4,
    pub is_faces: bool,
    /// The middle of a part that lets the ones behind it through, in the axes of the file. These
    /// are drawn from back to front.
    pub blends: Option<Vec3>,
}

impl GpuModel {
    /// Takes as long as the scene is large, so not for the interface thread. The copies are part
    /// of the next submit.
    pub fn new(
        gpu: &GpuContext,
        renderer: &Arc<Renderer>,
        scene: &Scene,
        cancel: &Cancel,
    ) -> Result<Self, RenderError> {
        gpu.checked(|| Self::create(gpu, renderer, scene, cancel))?
    }

    fn create(
        gpu: &GpuContext,
        renderer: &Arc<Renderer>,
        scene: &Scene,
        cancel: &Cancel,
    ) -> Result<Self, RenderError> {
        let check = || {
            if cancel.is_cancelled() {
                return Err(RenderError::Cancelled);
            }
            Ok(())
        };
        let mut meshes = Vec::with_capacity(scene.meshes.len());
        for mesh in &scene.meshes {
            check()?;
            let material = mesh.material.and_then(|at| scene.materials.get(at));
            let blends = material.is_some_and(|material| material.alpha == AlphaMode::Blend);
            let triangles = blends.then(|| Triangles::new(mesh)).flatten();
            meshes.push(GpuMesh {
                triangles,
                ..upload(gpu, mesh)?
            });
        }
        let plain = Material::default();
        let mut textures = Textures {
            gpu,
            scene,
            blank: texture(gpu, &[255; 4], [1, 1], false),
            views: HashMap::new(),
            bytes: 0,
        };
        let mut materials = Vec::with_capacity(scene.materials.len() + 1);
        for material in scene.materials.iter().chain([&plain]) {
            check()?;
            materials.push(textures.group(renderer, material));
        }
        let align = gpu.device.limits().min_uniform_buffer_offset_alignment;
        let stride = (PLACE_BYTES as u32).next_multiple_of(align.max(1));
        let places = place_bytes(scene.nodes.iter().map(|node| &node.world), stride);
        let places = buffer(gpu, "model places", &places, wgpu::BufferUsages::UNIFORM)?;
        let places = place_group(gpu, renderer, &places);
        let mut draws = Vec::new();
        for (number, node) in scene.nodes.iter().enumerate() {
            let mirrored = node.world.determinant() < 0.0;
            for index in &node.meshes {
                let Some(mesh) = scene.meshes.get(*index) else {
                    continue;
                };
                let material = mesh.material.filter(|at| *at < scene.materials.len());
                let material = material.unwrap_or(scene.materials.len());
                let about = scene.materials.get(material).unwrap_or(&plain);
                let blend = about.alpha == AlphaMode::Blend;
                let kind = match mesh.topology {
                    Topology::Triangles => Kind::Faces {
                        blend,
                        double_sided: about.double_sided,
                        // Without a cull it makes no difference.
                        mirrored: mirrored && !about.double_sided,
                    },
                    Topology::Lines => Kind::Lines,
                    Topology::Points => Kind::Points,
                };
                let is_faces = mesh.topology == Topology::Triangles;
                let middle = node.world.transform_point3(mesh.bounds.middle());
                draws.push(Draw {
                    pipeline: renderer.pipeline(gpu, kind),
                    node: number,
                    mesh: *index,
                    material,
                    place: number as u32 * stride,
                    world: node.world,
                    is_faces,
                    blends: (is_faces && blend).then_some(middle),
                });
            }
        }
        draws.sort_by_key(|draw| (draw.blends.is_some(), draw.is_faces, draw.material));
        let points = scene.vertices().max(1) as f32;
        let memory = textures.bytes + meshes.iter().map(GpuMesh::bytes).sum::<u64>();
        let wire = gpu.caps.wire_lines && draws.iter().any(|draw| draw.is_faces);
        Ok(Self {
            meshes,
            materials,
            places,
            stride,
            draws,
            wire: wire.then(|| renderer.pipeline(gpu, Kind::Wire)),
            grid: renderer.pipeline(gpu, Kind::Grid),
            // The points of a scan lie on surfaces, so their distance falls with the square root.
            point: scene.radius * 2.5 / points.sqrt(),
            renderer: Arc::clone(renderer),
            _memory: gpu.claim(memory),
        })
    }

    /// See [`GpuContext::generation`].
    pub fn generation(&self) -> u64 {
        self.renderer.generation
    }
}

pub(crate) fn buffer(
    gpu: &GpuContext,
    label: &str,
    contents: &[u8],
    usage: wgpu::BufferUsages,
) -> Result<wgpu::Buffer, RenderError> {
    let (needed, allowed) = (contents.len() as u64, gpu.caps.max_buffer);
    if needed > allowed {
        return Err(RenderError::TooLarge { needed, allowed });
    }
    let descriptor = wgpu::util::BufferInitDescriptor {
        label: Some(label),
        contents,
        usage,
    };
    Ok(gpu.device.create_buffer_init(&descriptor))
}

fn normal_words(normal: [f32; 3]) -> [i16; 4] {
    let normal = Vec3::from_array(normal).normalize_or_zero().to_array();
    let [x, y, z] = normal.map(|value| (value * 32767.0).round() as i16);
    [x, y, z, 0]
}

/// Puts other places and normals into the bytes of a mesh.
pub(crate) fn set_vertices(bytes: &mut [u8], positions: &[[f32; 3]], normals: &[[f32; 3]]) {
    let vertices = bytes
        .as_chunks_mut::<VERTEX_BYTES>()
        .0
        .iter_mut()
        .zip(positions);
    for (at, (vertex, position)) in vertices.enumerate() {
        vertex[..12].copy_from_slice(bytemuck::cast_slice(position));
        if let Some(normal) = normals.get(at) {
            vertex[12..20].copy_from_slice(bytemuck::cast_slice(&normal_words(*normal)));
        }
    }
}

pub(crate) fn vertex_bytes(mesh: &Mesh) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(mesh.positions.len() * VERTEX_BYTES);
    for (at, position) in mesh.positions.iter().enumerate() {
        let normal = mesh.normals.get(at).copied().unwrap_or_default();
        let uvs = [0, 1].map(|set| mesh.uvs[set].get(at).copied().unwrap_or_default());
        let color = mesh.colors.get(at).copied().unwrap_or([u16::MAX; 4]);
        bytes.extend_from_slice(bytemuck::cast_slice(position));
        bytes.extend_from_slice(bytemuck::cast_slice(&normal_words(normal)));
        bytes.extend_from_slice(bytemuck::cast_slice(uvs.as_flattened()));
        bytes.extend_from_slice(bytemuck::cast_slice(&color));
    }
    bytes
}

fn upload(gpu: &GpuContext, mesh: &Mesh) -> Result<GpuMesh, RenderError> {
    let bytes = vertex_bytes(mesh);
    let vertices = buffer(gpu, "model vertices", &bytes, wgpu::BufferUsages::VERTEX)?;
    if mesh.topology == Topology::Points {
        return Ok(GpuMesh {
            vertices,
            indices: None,
            count: mesh.positions.len() as u32,
            triangles: None,
        });
    }
    let indices = bytemuck::cast_slice(&mesh.indices);
    let indices = buffer(gpu, "model indices", indices, wgpu::BufferUsages::INDEX)?;
    Ok(GpuMesh {
        vertices,
        indices: Some(indices),
        count: mesh.indices.len() as u32,
        triangles: None,
    })
}

/// One block for each node, `stride` bytes apart.
pub(crate) fn place_bytes<'a>(worlds: impl Iterator<Item = &'a Mat4>, stride: u32) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(worlds.size_hint().0 * stride as usize);
    for world in worlds {
        let normal = normal_matrix(world);
        let words = UniformWords::<{ PLACE_BYTES as usize / 4 }>::new()
            .floats(&world.to_cols_array())
            .matrix(&normal.to_cols_array_2d())
            .finish();
        bytes.extend_from_slice(bytemuck::cast_slice(&words));
        bytes.resize(bytes.len().next_multiple_of(stride as usize), 0);
    }
    bytes
}

pub(crate) fn place_group(
    gpu: &GpuContext,
    renderer: &Renderer,
    places: &wgpu::Buffer,
) -> wgpu::BindGroup {
    gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("model places"),
        layout: &renderer.place_layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: places,
                offset: 0,
                size: std::num::NonZero::new(PLACE_BYTES),
            }),
        }],
    })
}

/// The cofactors, which are the inverse transpose without its division, so a flat scale works too.
fn normal_matrix(world: &Mat4) -> Mat3 {
    let m = Mat3::from_mat4(*world);
    let (x, y, z) = (m.x_axis, m.y_axis, m.z_axis);
    let cofactors = Mat3::from_cols(y.cross(z), z.cross(x), x.cross(y));
    let size = cofactors.to_cols_array().into_iter().map(f32::abs);
    let size = size.fold(f32::MIN_POSITIVE, f32::max);
    // The shader takes very short normals for missing ones.
    cofactors * (m.determinant().signum() / size)
}

/// Uploads each texture once for every way in which it is read.
struct Textures<'a> {
    gpu: &'a GpuContext,
    scene: &'a Scene,
    blank: wgpu::TextureView,
    views: HashMap<(usize, bool), wgpu::TextureView>,
    /// Of all textures so far.
    bytes: u64,
}

impl Textures<'_> {
    fn view(&mut self, map: Option<TextureRef>, is_color: bool) -> wgpu::TextureView {
        let found = map.and_then(|map| Some((map.texture, self.scene.textures.get(map.texture)?)));
        let Some((index, found)) = found else {
            return self.blank.clone();
        };
        let gpu = self.gpu;
        let bytes = &mut self.bytes;
        let view = self.views.entry((index, is_color)).or_insert_with(|| {
            let pixels = &found.pixels;
            // The smaller versions add a third.
            *bytes += pixels.bytes().len() as u64 * 4 / 3;
            texture(gpu, pixels.bytes(), [pixels.width, pixels.height], is_color)
        });
        view.clone()
    }

    fn sampler(&self, map: Option<TextureRef>) -> wgpu::Sampler {
        let found = map.and_then(|map| self.scene.textures.get(map.texture));
        let wrap = |axis: usize| match found.map(|texture: &Texture| texture.wrap[axis]) {
            Some(Wrap::Clamp) => wgpu::AddressMode::ClampToEdge,
            Some(Wrap::Mirror) => wgpu::AddressMode::MirrorRepeat,
            Some(Wrap::Repeat) | None => wgpu::AddressMode::Repeat,
        };
        let nearest = found.is_some_and(|texture| texture.nearest);
        self.gpu.device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("model"),
            address_mode_u: wrap(0),
            address_mode_v: wrap(1),
            mag_filter: if nearest {
                wgpu::FilterMode::Nearest
            } else {
                wgpu::FilterMode::Linear
            },
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            // Only allowed when every filter is linear.
            anisotropy_clamp: if nearest { 1 } else { 8 },
            ..Default::default()
        })
    }

    fn group(&mut self, renderer: &Renderer, material: &Material) -> wgpu::BindGroup {
        // In the order of the bits in the shader. The first and the last one are colours.
        let maps = [
            material.base_map,
            material.metal_rough_map,
            material.normal_map,
            material.occlusion_map,
            material.emissive_map,
        ];
        let bits = |wanted: &dyn Fn(TextureRef) -> bool| {
            let maps = maps.iter().enumerate();
            let set = maps.filter(|(_, map)| map.is_some_and(wanted));
            set.fold(0, |bits, (at, _)| bits | 1 << at)
        };
        let count = self.scene.textures.len();
        let cutoff = match material.alpha {
            AlphaMode::Mask(cutoff) => cutoff,
            _ => 0.0,
        };
        let [r, g, b] = material.emissive;
        let words = UniformWords::<{ MATERIAL_BYTES as usize / 4 }>::new()
            .floats(&material.base)
            .floats(&[r, g, b, cutoff])
            .floats(&[
                material.metallic,
                material.roughness,
                material.normal_scale,
                material.occlusion_strength,
            ])
            .floats(&material.uv_transform[0])
            .int(0)
            .floats(&material.uv_transform[1])
            .int(0)
            .int(bits(&|map| map.texture < count))
            .int(bits(&|map| map.uv == 1))
            .int(material.unlit.into())
            .int((material.alpha == AlphaMode::Blend).into())
            .finish();
        let uniform = self
            .gpu
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("model material"),
                contents: bytemuck::cast_slice(&words),
                usage: wgpu::BufferUsages::UNIFORM,
            });
        let views = [0, 1, 2, 3, 4].map(|at| self.view(maps[at], at == 0 || at == 4));
        let samplers = maps.map(|map| self.sampler(map));
        let mut entries = vec![wgpu::BindGroupEntry {
            binding: 0,
            resource: uniform.as_entire_binding(),
        }];
        for (at, (view, sampler)) in (0..).zip(views.iter().zip(&samplers)) {
            entries.push(wgpu::BindGroupEntry {
                binding: at * 2 + 1,
                resource: wgpu::BindingResource::TextureView(view),
            });
            entries.push(wgpu::BindGroupEntry {
                binding: at * 2 + 2,
                resource: wgpu::BindingResource::Sampler(sampler),
            });
        }
        self.gpu
            .device
            .create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("model material"),
                layout: &renderer.material_layout,
                entries: &entries,
            })
    }
}

/// A texture with all its smaller versions.
fn texture(gpu: &GpuContext, pixels: &[u8], size: [u32; 2], is_color: bool) -> wgpu::TextureView {
    // Older GPUs take less than the loader lets through.
    let mut small = None;
    let mut size = size;
    while size[0].max(size[1]) > gpu.caps.max_texture_2d {
        let (half, new) = mips::half(small.as_deref().unwrap_or(pixels), size, is_color);
        (small, size) = (Some(half), new);
    }
    let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("model"),
        size: extent(size),
        mip_level_count: mips::level_count(size[0], size[1]),
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: if is_color {
            wgpu::TextureFormat::Rgba8UnormSrgb
        } else {
            wgpu::TextureFormat::Rgba8Unorm
        },
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    for level in 0..texture.mip_level_count() {
        if level > 0 {
            let (half, new) = mips::half(small.as_deref().unwrap_or(pixels), size, is_color);
            (small, size) = (Some(half), new);
        }
        gpu.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                mip_level: level,
                ..texture.as_image_copy()
            },
            small.as_deref().unwrap_or(pixels),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(size[0] * 4),
                rows_per_image: None,
            },
            extent(size),
        );
    }
    texture.create_view(&wgpu::TextureViewDescriptor::default())
}

pub(crate) fn extent([width, height]: [u32; 2]) -> wgpu::Extent3d {
    wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normals_stay_upright_on_a_stretched_model() {
        let world = Mat4::from_scale(Vec3::new(1.0, 10.0, -1.0));
        // A slope of 45 degrees becomes steep, so its normal turns to the side.
        let normal = normal_matrix(&world) * Vec3::new(1.0, 1.0, 0.0);
        let slope = Vec3::new(1.0, -10.0, 0.0);
        assert!(normal.dot(slope).abs() < 1e-5 && normal.x > 0.0, "{normal}");
        assert!((normal_matrix(&world) * Vec3::Z).z < 0.0);
    }
}
