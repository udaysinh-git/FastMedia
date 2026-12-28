//! Movements of a model: the clips of a glTF file, the joints that they move, and the meshes that
//! joints and shape targets bend.
//!
//! [`Scene::pose`] works one moment out on the CPU, so a click finds the model where it is seen and
//! the renderer needs no other shader. Large meshes are shared between a few threads.

use std::ops::Range;

use glam::{Mat3, Mat4, Quat, Vec3};

use fm_core::Cancel;

use crate::{Aabb, Mesh, Scene};

/// From here on a mesh is worth more than one thread.
const MANY: usize = 40_000;
const MOST_THREADS: usize = 8;

/// The clips of a file and what they move.
#[derive(Clone, Debug, Default)]
pub struct Rig {
    pub clips: Vec<Clip>,
    /// Every node of the file that is shown, a parent before its children.
    pub(crate) joints: Vec<Joint>,
    pub(crate) skins: Vec<Skin>,
}

#[derive(Clone, Debug, Default)]
pub struct Clip {
    /// Empty when the file gives none.
    pub name: String,
    /// In seconds.
    pub length: f32,
    pub(crate) channels: Vec<Channel>,
}

/// A node with the place that it has without a clip.
#[derive(Clone, Debug)]
pub(crate) struct Joint {
    pub parent: Option<usize>,
    pub place: Place,
    /// Of the shape targets of its mesh.
    pub weights: Vec<f32>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Place {
    Matrix(Mat4),
    Parts {
        translation: Vec3,
        rotation: Quat,
        scale: Vec3,
    },
}

impl Place {
    pub fn matrix(&self) -> Mat4 {
        match self {
            Self::Matrix(matrix) => *matrix,
            Self::Parts {
                translation,
                rotation,
                scale,
            } => Mat4::from_scale_rotation_translation(*scale, *rotation, *translation),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Skin {
    /// Into [`Rig::joints`]. `None` for a node that is not shown.
    pub joints: Vec<Option<usize>>,
    /// From the mesh to each joint, as it was made.
    pub back: Vec<Mat4>,
}

/// How the vertices of a mesh follow joints and shape targets.
#[derive(Clone, Debug, Default)]
pub struct Bend {
    /// Up to four joints of the skin for each vertex, or empty.
    pub(crate) joints: Vec<[u16; 4]>,
    pub(crate) weights: Vec<[f32; 4]>,
    pub(crate) targets: Vec<Target>,
}

/// What a shape adds to each vertex. The normals may be empty.
#[derive(Clone, Debug, Default)]
pub(crate) struct Target {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
}

impl Bend {
    /// Whether every list belongs to a mesh with this many vertices.
    pub(crate) fn fits(&self, count: usize) -> bool {
        let fits = |length: usize| length == count;
        let targets = self.targets.iter();
        (self.joints.is_empty() || fits(self.joints.len()) && fits(self.weights.len()))
            && targets.clone().all(|target| fits(target.positions.len()))
            && targets
                .filter(|target| !target.normals.is_empty())
                .all(|target| fits(target.normals.len()))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Path {
    Translation,
    Rotation,
    Scale,
    Weights,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Between {
    Step,
    #[default]
    Linear,
    Cubic,
}

/// One value of one joint over time.
#[derive(Clone, Debug)]
pub(crate) struct Channel {
    pub joint: usize,
    pub path: Path,
    pub between: Between,
    pub times: Vec<f32>,
    /// `width` numbers for each time, and three times as many for [`Between::Cubic`].
    pub values: Vec<f32>,
    pub width: usize,
}

impl Channel {
    /// `None` when the numbers do not belong together.
    pub fn checked(self) -> Option<Self> {
        let per_key = match self.between {
            Between::Cubic => 3,
            _ => 1,
        };
        let wanted = self.times.len().checked_mul(self.width * per_key)?;
        let is_sorted = self.times.is_sorted_by(|a, b| a <= b);
        let is_good = !self.times.is_empty()
            && self.width > 0
            && self.values.len() == wanted
            && is_sorted
            && self.times.iter().all(|time| time.is_finite())
            && self.values.iter().all(|value| value.is_finite());
        is_good.then_some(self)
    }

    /// The numbers of a key: 0 the way in, 1 the value, 2 the way out.
    fn key(&self, key: usize, part: usize) -> &[f32] {
        let start = match self.between {
            Between::Cubic => (key * 3 + part) * self.width,
            _ => key * self.width,
        };
        self.values.get(start..start + self.width).unwrap_or(&[])
    }

    fn at(&self, seconds: f32) -> Vec<f32> {
        let next = self.times.partition_point(|time| *time <= seconds);
        if next == 0 {
            return self.key(0, 1).to_vec();
        }
        let last = next - 1;
        if next == self.times.len() || self.between == Between::Step {
            return self.key(last, 1).to_vec();
        }
        let length = self.times[next] - self.times[last];
        let part = if length > 0.0 {
            (seconds - self.times[last]) / length
        } else {
            0.0
        };
        let (from, to) = (self.key(last, 1), self.key(next, 1));
        if self.between == Between::Cubic {
            let (out, back) = (self.key(last, 2), self.key(next, 0));
            let (p2, p3) = (part * part, part * part * part);
            let of = |at: usize| {
                (2.0 * p3 - 3.0 * p2 + 1.0) * from[at]
                    + length * (p3 - 2.0 * p2 + part) * out[at]
                    + (3.0 * p2 - 2.0 * p3) * to[at]
                    + length * (p3 - p2) * back[at]
            };
            return (0..self.width).map(of).collect();
        }
        if let (Path::Rotation, Some(from), Some(to)) =
            (self.path, from.first_chunk::<4>(), to.first_chunk::<4>())
        {
            let (from, to) = (quat(*from), quat(*to));
            return from.slerp(to, part).to_array().to_vec();
        }
        let pairs = from.iter().zip(to);
        pairs.map(|(from, to)| from + (to - from) * part).collect()
    }
}

/// Files have rotations that are a little too long or nothing at all.
pub(crate) fn quat(numbers: [f32; 4]) -> Quat {
    let rotation = Quat::from_array(numbers);
    if rotation.is_finite() && rotation.length_squared() > 1e-12 {
        rotation.normalize()
    } else {
        Quat::IDENTITY
    }
}

/// A model at one moment.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pose {
    /// In the place of [`crate::Node::world`], one for each node.
    pub places: Vec<Mat4>,
    pub bent: Vec<Bent>,
}

/// The vertices of a mesh at a node, still to be moved by its place.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bent {
    /// Into [`Scene::nodes`].
    pub node: usize,
    /// Into [`Scene::meshes`].
    pub mesh: usize,
    pub positions: Vec<[f32; 3]>,
    /// Empty when the mesh has none.
    pub normals: Vec<[f32; 3]>,
}

impl Pose {
    pub fn bent(&self, node: usize, mesh: usize) -> Option<&Bent> {
        let mut all = self.bent.iter();
        all.find(|bent| bent.node == node && bent.mesh == mesh)
    }
}

impl Scene {
    /// Where everything is at this time of a clip. `None` without such a clip.
    pub fn pose(&self, clip: usize, seconds: f32) -> Option<Pose> {
        let rig = self.rig.as_ref()?;
        let clip = rig.clips.get(clip)?;
        let (worlds, weights) = rig.at(clip, seconds);
        let mut pose = Pose::default();
        for (number, node) in self.nodes.iter().enumerate() {
            let joint = node.joint;
            let world = joint.and_then(|joint| worlds.get(joint)).copied();
            let world = world.unwrap_or(node.world);
            let skin = node.skin.and_then(|skin| rig.skins.get(skin));
            let bones = skin.map(|skin| skin.at(&worlds));
            let shapes = joint.and_then(|joint| weights.get(joint));
            let shapes = shapes.map_or(&[][..], Vec::as_slice);
            // Joints move a mesh from where it was made to its place in the scene.
            let mut is_placed = false;
            for index in &node.meshes {
                let Some(mesh) = self.meshes.get(*index) else {
                    continue;
                };
                let Some(bend) = &mesh.bend else { continue };
                let bones = bones.as_deref().filter(|_| !bend.joints.is_empty());
                is_placed |= bones.is_some();
                let (positions, normals) = bent(mesh, bend, shapes, bones);
                pose.bent.push(Bent {
                    node: number,
                    mesh: *index,
                    positions,
                    normals,
                });
            }
            pose.places
                .push(if is_placed { Mat4::IDENTITY } else { world });
        }
        Some(pose)
    }
}

/// Moments of each clip that are looked at to find out how far it goes.
const MOMENTS: usize = 24;
/// Vertices that may be moved for that in all, twice.
const MOST_MOVED: usize = 4_000_000;
/// A clip that carries the model further than so many times its own size would leave it tiny.
const FURTHEST: f32 = 4.0;

impl Scene {
    /// For each clip, a box and the sphere around its middle that hold the model all the time.
    /// `None` for a clip that goes too far, and for the last ones when there is too much to do.
    pub fn reaches(&self, cancel: &Cancel) -> Vec<Option<(Aabb, f32)>> {
        let clips = self.rig.as_ref().map_or(&[][..], |rig| &rig.clips);
        let mut left = MOST_MOVED / self.vertices().max(1);
        let each = (left / clips.len().max(1)).clamp(3, MOMENTS);
        let reach = |clip: usize| {
            if left < each || cancel.is_cancelled() {
                return None;
            }
            left -= each;
            self.reach(clip, each)
        };
        (0..clips.len()).map(reach).collect()
    }

    fn reach(&self, clip: usize, moments: usize) -> Option<(Aabb, f32)> {
        let length = self.rig.as_ref()?.clips.get(clip)?.length;
        let mut bounds = Aabb::EMPTY;
        let points = |each: &mut dyn FnMut(Vec3)| {
            for moment in 0..moments {
                let at = length * moment as f32 / (moments - 1) as f32;
                let pose = self.pose(clip, at)?;
                for (number, node) in self.nodes.iter().enumerate() {
                    let place = pose.places.get(number)?;
                    for index in &node.meshes {
                        let bent = pose.bent(number, *index);
                        let still = || self.meshes.get(*index).map(|mesh| &mesh.positions);
                        for point in bent.map(|bent| &bent.positions).or_else(still)? {
                            let point = place.transform_point3(Vec3::from_array(*point));
                            if point.is_finite() {
                                each(point);
                            }
                        }
                    }
                }
            }
            Some(())
        };
        points(&mut |point| bounds.add(point))?;
        let middle = bounds.middle();
        let mut most = 0.0_f32;
        points(&mut |point| most = most.max(point.distance_squared(middle)))?;
        let radius = most.sqrt();
        (!bounds.is_empty() && radius <= self.radius * FURTHEST).then_some((bounds, radius))
    }
}

impl Rig {
    /// The matrices of all joints, and the weights of their shapes.
    fn at(&self, clip: &Clip, seconds: f32) -> (Vec<Mat4>, Vec<Vec<f32>>) {
        let mut places: Vec<Place> = self.joints.iter().map(|joint| joint.place).collect();
        let mut weights: Vec<Vec<f32>> = self
            .joints
            .iter()
            .map(|joint| joint.weights.clone())
            .collect();
        for channel in &clip.channels {
            let value = channel.at(seconds);
            if channel.path == Path::Weights {
                if let Some(weights) = weights.get_mut(channel.joint) {
                    *weights = value;
                }
                continue;
            }
            // The format allows no clip to move a node with a matrix.
            let Some(Place::Parts {
                translation,
                rotation,
                scale,
            }) = places.get_mut(channel.joint)
            else {
                continue;
            };
            match (channel.path, &value[..]) {
                (Path::Rotation, [x, y, z, w]) => *rotation = quat([*x, *y, *z, *w]),
                (Path::Translation, [x, y, z]) => *translation = Vec3::new(*x, *y, *z),
                (Path::Scale, [x, y, z]) => *scale = Vec3::new(*x, *y, *z),
                _ => {}
            }
        }
        let mut worlds: Vec<Mat4> = Vec::with_capacity(places.len());
        for (joint, place) in self.joints.iter().zip(&places) {
            let parent = joint.parent.and_then(|parent| worlds.get(parent));
            worlds.push(parent.copied().unwrap_or(Mat4::IDENTITY) * place.matrix());
        }
        (worlds, weights)
    }
}

impl Skin {
    fn at(&self, worlds: &[Mat4]) -> Vec<Mat4> {
        let joints = self.joints.iter().enumerate();
        let joints = joints.map(|(number, joint)| {
            let world = joint.and_then(|joint| worlds.get(joint)).copied();
            let back = self.back.get(number).copied();
            world.unwrap_or(Mat4::IDENTITY) * back.unwrap_or(Mat4::IDENTITY)
        });
        joints.collect()
    }
}

type Vectors = Vec<[f32; 3]>;

fn bent(mesh: &Mesh, bend: &Bend, shapes: &[f32], bones: Option<&[Mat4]>) -> (Vectors, Vectors) {
    let mut positions = mesh.positions.clone();
    let mut normals = mesh.normals.clone();
    let threads = if positions.len() < MANY {
        1
    } else {
        let all = std::thread::available_parallelism();
        all.map_or(1, |all| all.get().min(MOST_THREADS))
    };
    let share = positions.len().div_ceil(threads).max(1);
    let work = |range: Range<usize>, positions: &mut [[f32; 3]], normals: &mut [[f32; 3]]| {
        bend_part(bend, shapes, bones, range, positions, normals);
    };
    if threads == 1 {
        work(0..positions.len(), &mut positions, &mut normals);
        return (positions, normals);
    }
    std::thread::scope(|scope| {
        // Without normals each part gets an empty list.
        let mut rest = normals.chunks_mut(share);
        for (number, part) in positions.chunks_mut(share).enumerate() {
            let normals = rest.next().unwrap_or_default();
            let start = number * share;
            scope.spawn(move || work(start..start + part.len(), part, normals));
        }
    });
    (positions, normals)
}

/// The lists have as many entries as `range`, or none.
fn bend_part(
    bend: &Bend,
    shapes: &[f32],
    bones: Option<&[Mat4]>,
    range: Range<usize>,
    positions: &mut [[f32; 3]],
    normals: &mut [[f32; 3]],
) {
    let add = |to: &mut [[f32; 3]], from: &[[f32; 3]], weight: f32| {
        let from = from.get(range.clone()).unwrap_or_default();
        for (to, from) in to.iter_mut().zip(from) {
            for (to, from) in to.iter_mut().zip(from) {
                *to += from * weight;
            }
        }
    };
    for (target, weight) in bend.targets.iter().zip(shapes) {
        if *weight != 0.0 {
            add(positions, &target.positions, *weight);
            add(normals, &target.normals, *weight);
        }
    }
    let Some(bones) = bones else { return };
    let joints = bend.joints.get(range.clone()).unwrap_or_default();
    let weights = bend.weights.get(range).unwrap_or_default();
    for (at, (joints, weights)) in joints.iter().zip(weights).enumerate() {
        let mut matrix = Mat4::ZERO;
        let mut sum = 0.0;
        for (joint, weight) in joints.iter().zip(weights) {
            if let Some(bone) = bones.get(usize::from(*joint))
                && *weight > 0.0
            {
                matrix += *bone * *weight;
                sum += weight;
            }
        }
        if sum <= 0.0 {
            continue;
        }
        let matrix = matrix * (1.0 / sum);
        let moved = matrix.transform_point3(Vec3::from_array(positions[at]));
        positions[at] = moved.to_array();
        if let Some(normal) = normals.get_mut(at) {
            let turned = Mat3::from_mat4(matrix) * Vec3::from_array(*normal);
            *normal = turned.normalize_or_zero().to_array();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn channel(between: Between, values: &[f32]) -> Channel {
        let channel = Channel {
            joint: 0,
            path: Path::Translation,
            between,
            times: vec![1.0, 3.0],
            values: values.to_vec(),
            width: 1,
        };
        channel.checked().unwrap()
    }

    #[test]
    fn values_between_two_keys() {
        let line = channel(Between::Linear, &[2.0, 6.0]);
        assert_eq!(
            [0.0, 1.5, 9.0].map(|time| line.at(time)[0]),
            [2.0, 3.0, 6.0]
        );
        let step = channel(Between::Step, &[2.0, 6.0]);
        assert_eq!([2.9, 3.0].map(|time| step.at(time)[0]), [2.0, 6.0]);
        // Without slopes a cubic is flat at its keys and half way in the middle.
        let cubic = channel(Between::Cubic, &[0.0, 2.0, 0.0, 0.0, 6.0, 0.0]);
        assert_eq!([1.0, 2.0].map(|time| cubic.at(time)[0]), [2.0, 4.0]);
        let slope = channel(Between::Cubic, &[0.0, 0.0, 1.0, 1.0, 2.0, 0.0]);
        assert!((slope.at(2.5)[0] - 1.5).abs() < 1e-6, "a straight line");
        let short = Channel {
            values: vec![1.0],
            ..line
        };
        assert!(short.checked().is_none());
    }
}
