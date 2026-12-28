//! The order of the triangles of a transparent part. One that overlaps itself is only right when what
//! is behind is drawn first.

use fm_model::glam::{Mat4, Vec3};
use fm_model::{Mesh, Orbit, Topology};

/// With more triangles a turn of the model would wait for the sorting. Such a part keeps the order
/// of its file.
const MOST: usize = 50_000;

pub(crate) struct Triangles {
    corners: Vec<[u32; 3]>,
    middles: Vec<Vec3>,
}

fn middles(corners: &[[u32; 3]], positions: &[[f32; 3]]) -> Vec<Vec3> {
    let at = |index: u32| positions.get(index as usize).copied().unwrap_or_default();
    let middle = |corners: &[u32; 3]| {
        let sum: Vec3 = corners.iter().map(|one| Vec3::from_array(at(*one))).sum();
        sum / 3.0
    };
    corners.iter().map(middle).collect()
}

impl Triangles {
    /// `None` for a mesh that is not sorted.
    pub fn new(mesh: &Mesh) -> Option<Self> {
        let (corners, _) = mesh.indices.as_chunks::<3>();
        if mesh.topology != Topology::Triangles || !(2..=MOST).contains(&corners.len()) {
            return None;
        }
        Some(Self {
            middles: middles(corners, &mesh.positions),
            corners: corners.to_vec(),
        })
    }

    /// The indices from back to front. `place` leads from the mesh to the axes of the camera, and
    /// `bent` has the vertices when a clip has moved them.
    pub fn sorted(&self, camera: &Orbit, place: &Mat4, bent: Option<&[[f32; 3]]>) -> Vec<[u32; 3]> {
        let bent = bent.map(|positions| middles(&self.corners, positions));
        let middles = bent.as_ref().unwrap_or(&self.middles);
        let (eye, toward) = (camera.eye(), camera.axes().2);
        let far = |middle: &Vec3| {
            let point = place.transform_point3(*middle);
            if camera.flat {
                -point.dot(toward)
            } else {
                point.distance_squared(eye)
            }
        };
        let mut order: Vec<(f32, [u32; 3])> = middles
            .iter()
            .map(far)
            .zip(self.corners.iter().copied())
            .collect();
        order.sort_by(|(a, _), (b, _)| b.total_cmp(a));
        order.into_iter().map(|(_, corners)| corners).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn triangles_come_from_back_to_front() {
        let layer = |z: f32| [[0.0, 0.0, z], [1.0, 0.0, z], [0.0, 1.0, z]];
        let mesh = Mesh {
            positions: [layer(1.0), layer(-1.0), layer(0.0)].concat(),
            indices: (0..9).collect(),
            topology: Topology::Triangles,
            ..Mesh::default()
        };
        let triangles = Triangles::new(&mesh).unwrap();
        for flat in [false, true] {
            let mut camera = Orbit::new(flat);
            camera.frame(Vec3::ZERO, 2.0, 1.0);
            (camera.yaw, camera.pitch) = (0.0, 0.0);
            let firsts = |place: &Mat4, bent: Option<&[[f32; 3]]>| {
                let sorted = triangles.sorted(&camera, place, bent);
                sorted.iter().map(|corners| corners[0]).collect::<Vec<_>>()
            };
            assert_eq!(firsts(&Mat4::IDENTITY, None), [3, 6, 0]);
            let behind = Mat4::from_rotation_y(std::f32::consts::PI);
            assert_eq!(firsts(&behind, None), [0, 6, 3]);
            let bent = [layer(0.0), layer(1.0), layer(-1.0)].concat();
            assert_eq!(firsts(&Mat4::IDENTITY, Some(&bent)), [6, 0, 3]);
        }
    }
}
