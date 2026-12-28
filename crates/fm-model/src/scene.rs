use std::sync::Arc;

use fm_core::tune;
use fm_core::{Cancel, DecodeError, PixelBuf};
use glam::{Mat4, Vec3};

use crate::anim::{Bend, Rig};
use crate::check;

/// Everything a loader has read. Right handed, with the axis of [`Scene::up`] pointing up.
#[derive(Clone, Debug, Default)]
pub struct Scene {
    pub meshes: Vec<Mesh>,
    pub materials: Vec<Material>,
    pub textures: Vec<Texture>,
    pub nodes: Vec<Node>,
    /// Of all nodes, in the axes of the file.
    pub bounds: Aabb,
    /// Of the sphere around the middle of `bounds` that holds everything.
    pub radius: f32,
    pub up: UpAxis,
    pub warnings: Vec<Warning>,
    /// When the file has clips.
    pub rig: Option<Rig>,
}

/// What a model shows less than it should.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Warning {
    /// The name in the file.
    MissingTexture(String),
    MissingFile(String),
    /// The file ends too early, or parts of it make no sense.
    Damaged,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum UpAxis {
    #[default]
    Y,
    Z,
}

impl UpAxis {
    /// For formats that do not say it, apart from STL.
    pub(crate) fn usual() -> Self {
        match tune::UP_OTHER.choice() {
            0 => Self::Y,
            _ => Self::Z,
        }
    }

    /// Turns the axes of the file so that +Y points up.
    pub fn to_y_up(self) -> Mat4 {
        match self {
            Self::Y => Mat4::IDENTITY,
            Self::Z => Mat4::from_cols_array_2d(&[
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 0.0, -1.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ]),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Topology {
    #[default]
    Triangles,
    Lines,
    Points,
}

/// One draw: vertices with one material.
#[derive(Clone, Debug, Default)]
pub struct Mesh {
    pub topology: Topology,
    pub positions: Vec<[f32; 3]>,
    /// Empty or one per vertex. A normal of length 0 asks for flat shading.
    pub normals: Vec<[f32; 3]>,
    /// Each empty or one per vertex, with the origin at the upper left of the texture.
    pub uvs: [Vec<[f32; 2]>; 2],
    /// Empty or one per vertex. Linear light with straight alpha, 65535 is 1.
    pub colors: Vec<[u16; 4]>,
    /// Groups of three or two. Not used for points.
    pub indices: Vec<u32>,
    pub material: Option<usize>,
    pub bounds: Aabb,
    /// Only in a file with clips.
    pub bend: Option<Bend>,
}

/// Metallic roughness material of glTF, which the other formats are translated to.
#[derive(Clone, Debug)]
pub struct Material {
    /// Linear light.
    pub base: [f32; 4],
    pub base_map: Option<TextureRef>,
    pub metallic: f32,
    pub roughness: f32,
    /// Roughness in green, metal in blue.
    pub metal_rough_map: Option<TextureRef>,
    pub normal_scale: f32,
    pub normal_map: Option<TextureRef>,
    pub occlusion_strength: f32,
    pub occlusion_map: Option<TextureRef>,
    /// Linear light, may be above 1.
    pub emissive: [f32; 3],
    pub emissive_map: Option<TextureRef>,
    pub alpha: AlphaMode,
    pub double_sided: bool,
    pub unlit: bool,
    /// Two rows that take `(u, v, 1)` to the place in the texture.
    pub uv_transform: [[f32; 3]; 2],
}

impl Default for Material {
    /// Matte and light grey, seen from both sides.
    fn default() -> Self {
        Self {
            base: [0.6, 0.6, 0.6, 1.0],
            base_map: None,
            metallic: 0.0,
            roughness: 0.6,
            metal_rough_map: None,
            normal_scale: 1.0,
            normal_map: None,
            occlusion_strength: 1.0,
            occlusion_map: None,
            emissive: [0.0; 3],
            emissive_map: None,
            alpha: AlphaMode::Opaque,
            double_sided: true,
            unlit: false,
            uv_transform: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum AlphaMode {
    #[default]
    Opaque,
    /// Nothing is drawn below this alpha.
    Mask(f32),
    Blend,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TextureRef {
    /// Index into [`Scene::textures`].
    pub texture: usize,
    /// Index into [`Mesh::uvs`].
    pub uv: usize,
}

#[derive(Clone, Debug)]
pub struct Texture {
    /// `Rgba8` without padding between the rows and with straight alpha.
    pub pixels: Arc<PixelBuf>,
    pub wrap: [Wrap; 2],
    /// Square texels when enlarged.
    pub nearest: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Wrap {
    #[default]
    Repeat,
    Mirror,
    Clamp,
}

/// A place in the scene. The hierarchy of the file is already multiplied out.
#[derive(Clone, Debug, Default)]
pub struct Node {
    pub world: Mat4,
    pub meshes: Vec<usize>,
    /// Its place in the joints of [`Scene::rig`].
    pub(crate) joint: Option<usize>,
    pub(crate) skin: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Aabb {
    pub min: Vec3,
    pub max: Vec3,
}

impl Default for Aabb {
    fn default() -> Self {
        Self::EMPTY
    }
}

impl Aabb {
    pub const EMPTY: Self = Self {
        min: Vec3::INFINITY,
        max: Vec3::NEG_INFINITY,
    };

    pub fn is_empty(&self) -> bool {
        !self.min.cmple(self.max).all()
    }

    pub fn add(&mut self, point: Vec3) {
        self.min = self.min.min(point);
        self.max = self.max.max(point);
    }

    pub fn middle(&self) -> Vec3 {
        if self.is_empty() {
            return Vec3::ZERO;
        }
        self.min + (self.max - self.min) * 0.5
    }

    /// The box around this one after it was moved.
    pub fn moved(&self, by: &Mat4) -> Self {
        let mut moved = Self::EMPTY;
        if !self.is_empty() {
            for corner in 0..8 {
                let side = |bit: u32, low: f32, high: f32| {
                    if corner >> bit & 1 == 0 { low } else { high }
                };
                moved.add(by.transform_point3(Vec3::new(
                    side(0, self.min.x, self.max.x),
                    side(1, self.min.y, self.max.y),
                    side(2, self.min.z, self.max.z),
                )));
            }
        }
        moved
    }
}

impl Scene {
    /// Every mesh once, for the formats without a hierarchy.
    pub(crate) fn plain(meshes: Vec<Mesh>, up: UpAxis) -> Self {
        let node = Node {
            world: Mat4::IDENTITY,
            meshes: (0..meshes.len()).collect(),
            ..Node::default()
        };
        Self {
            meshes,
            nodes: vec![node],
            up,
            ..Self::default()
        }
    }

    pub(crate) fn warn(&mut self, warning: Warning) {
        if !self.warnings.contains(&warning) {
            self.warnings.push(warning);
        }
    }

    /// Triangles that are drawn, a mesh in two places counts twice.
    pub fn triangles(&self) -> usize {
        self.drawn()
            .filter(|mesh| mesh.topology == Topology::Triangles)
            .map(|mesh| mesh.indices.len() / 3)
            .sum()
    }

    pub fn vertices(&self) -> usize {
        self.drawn().map(|mesh| mesh.positions.len()).sum()
    }

    fn drawn(&self) -> impl Iterator<Item = &Mesh> {
        let used = self.nodes.iter().flat_map(|node| &node.meshes);
        used.filter_map(|index| self.meshes.get(*index))
    }

    /// Makes sure that no later step can trip over numbers from the file, and measures the scene.
    pub(crate) fn finish(&mut self, cancel: &Cancel) -> Result<(), DecodeError> {
        let (materials, textures) = (self.materials.len(), self.textures.len());
        for material in &mut self.materials {
            for map in [
                &mut material.base_map,
                &mut material.metal_rough_map,
                &mut material.normal_map,
                &mut material.occlusion_map,
                &mut material.emissive_map,
            ] {
                if map.is_some_and(|map| map.texture >= textures || map.uv > 1) {
                    *map = None;
                }
            }
        }
        let mut is_damaged = false;
        for mesh in &mut self.meshes {
            check(cancel)?;
            is_damaged |= !mesh.repair();
            mesh.material = mesh.material.filter(|material| *material < materials);
        }
        if is_damaged {
            self.warn(Warning::Damaged);
        }
        let meshes = &self.meshes;
        let mut bounds = Aabb::EMPTY;
        self.nodes.retain_mut(|node| {
            node.meshes
                .retain(|mesh| meshes.get(*mesh).is_some_and(|mesh| !mesh.is_empty()));
            node.world.is_finite() && !node.meshes.is_empty()
        });
        for node in &self.nodes {
            for mesh in &node.meshes {
                let moved = meshes[*mesh].bounds.moved(&node.world);
                bounds.add(moved.min);
                bounds.add(moved.max);
            }
        }
        if bounds.is_empty() || !(bounds.max - bounds.min).is_finite() {
            return Err(DecodeError::damaged("the file holds no shape"));
        }
        self.bounds = bounds;
        self.radius = self.measure(cancel)?;
        Ok(())
    }

    /// The sphere around a box is up to 1.7 times too large, so the vertices are asked.
    fn measure(&self, cancel: &Cancel) -> Result<f32, DecodeError> {
        const MOST: usize = 20_000_000;
        let middle = self.bounds.middle();
        let rough = (self.bounds.max - middle).length();
        if self.vertices() > MOST {
            return Ok(rough);
        }
        let mut most = 0.0_f32;
        for node in &self.nodes {
            for mesh in &node.meshes {
                check(cancel)?;
                for position in &self.meshes[*mesh].positions {
                    let point = node.world.transform_point3(Vec3::from_array(*position));
                    most = most.max(point.distance_squared(middle));
                }
            }
        }
        Ok(most.sqrt().min(rough))
    }
}

impl Mesh {
    fn is_empty(&self) -> bool {
        self.positions.is_empty() || (self.topology != Topology::Points && self.indices.is_empty())
    }

    /// Returns false when something had to be left out.
    fn repair(&mut self) -> bool {
        let mut is_whole = true;
        let count = self.positions.len();
        for position in &mut self.positions {
            // Beyond this the square of a distance is not a number any more.
            if !position.iter().all(|value| value.abs() < 1e18) {
                *position = [0.0; 3];
                is_whole = false;
            }
        }
        for normal in &mut self.normals {
            if !normal.iter().all(|value| value.is_finite()) {
                *normal = [0.0; 3];
            }
        }
        for uv in self.uvs.iter_mut().flatten() {
            if !uv.iter().all(|value| value.is_finite()) {
                *uv = [0.0; 2];
            }
        }
        // A list of the wrong length belongs to other vertices.
        if self.normals.len() != count {
            self.normals = Vec::new();
        }
        for uvs in &mut self.uvs {
            if uvs.len() != count {
                *uvs = Vec::new();
            }
        }
        if self.colors.len() != count {
            self.colors = Vec::new();
        }
        let corners = match self.topology {
            Topology::Triangles => 3,
            Topology::Lines => 2,
            Topology::Points => 0,
        };
        if corners == 0 {
            self.indices = Vec::new();
        } else {
            let is_good = |group: &[u32]| group.iter().all(|index| (*index as usize) < count);
            let rest = self.indices.len() % corners;
            self.indices.truncate(self.indices.len() - rest);
            if !self.indices.chunks_exact(corners).all(is_good) {
                is_whole = false;
                let good = self
                    .indices
                    .chunks_exact(corners)
                    .filter(|group| is_good(group));
                self.indices = good.flatten().copied().collect();
            }
        }
        self.bounds = Aabb::EMPTY;
        for position in &self.positions {
            self.bounds.add(Vec3::from_array(*position));
        }
        is_whole
    }
}
