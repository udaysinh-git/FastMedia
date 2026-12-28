use glam::{Mat4, Vec2, Vec3, Vec4};

use crate::{Scene, Topology};
use fm_core::tune;

/// A camera that turns around a point. +Y is up, and at yaw and pitch 0 it looks along -Z.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Orbit {
    pub pivot: Vec3,
    /// Radians round, positive to the right of the model's front.
    pub yaw: f32,
    /// Radians up.
    pub pitch: f32,
    pub distance: f32,
    /// Radians from the lower to the upper edge.
    pub fov: f32,
    /// Of the model, for the limits of the distance.
    radius: f32,
}

/// From the eye through a pixel. The direction has the length 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ray {
    pub origin: Vec3,
    pub direction: Vec3,
}

/// A drag stops here, short of the pole.
const MAX_PITCH: f32 = 89.0;
/// Of the shorter side of the view.
const FILLS: f32 = 0.8;
/// What is left of the distance after one notch of the wheel.
pub fn notch() -> f32 {
    1.0 - tune::WHEEL_STEP.get() as f32 / 100.0
}

impl Default for Orbit {
    fn default() -> Self {
        Self {
            pivot: Vec3::ZERO,
            yaw: 35.0_f32.to_radians(),
            pitch: 20.0_f32.to_radians(),
            distance: 3.0,
            fov: 35.0_f32.to_radians(),
            radius: 1.0,
        }
    }
}

impl Orbit {
    /// Moves in or out until a sphere fills most of a view with these proportions. The direction
    /// stays.
    pub fn frame(&mut self, middle: Vec3, radius: f32, aspect: f32) {
        let radius = if radius > 0.0 { radius } else { 1.0 };
        let half = (self.fov * 0.5).tan() * aspect.clamp(0.05, 1.0);
        self.pivot = middle;
        self.radius = radius;
        self.distance = radius / (FILLS * half).atan().sin();
    }

    /// A drag by physical pixels in a view of this height, which is one full turn.
    pub fn turn(&mut self, delta: Vec2, height: f32) {
        let turn = delta * std::f32::consts::TAU / height.max(1.0);
        self.turn_by(-turn.x, turn.y);
    }

    /// In radians.
    pub fn turn_by(&mut self, yaw: f32, pitch: f32) {
        let most = MAX_PITCH.to_radians();
        self.yaw = (self.yaw + yaw) % std::f32::consts::TAU;
        self.pitch = (self.pitch + pitch).clamp(-most, most);
    }

    /// The model follows the pointer.
    pub fn pan(&mut self, delta: Vec2, height: f32) {
        let pixel = 2.0 * (self.fov * 0.5).tan() * self.distance / height.max(1.0);
        let (right, up, _) = self.axes();
        self.pivot += (up * delta.y - right * delta.x) * pixel;
    }

    /// Closer for positive notches. The point `toward` stays where it is on screen.
    pub fn dolly(&mut self, notches: f32, toward: Vec3) {
        let wanted = self.distance * notch().powf(notches);
        let distance = wanted.clamp(self.radius * 1e-3, self.radius * 1e2);
        let factor = distance / self.distance;
        self.pivot = toward + (self.pivot - toward) * factor;
        self.distance = distance;
    }

    /// To the right, up, and from the pivot to the eye.
    pub fn axes(&self) -> (Vec3, Vec3, Vec3) {
        let ((sin, cos), (rise, flat)) = (self.yaw.sin_cos(), self.pitch.sin_cos());
        let back = Vec3::new(sin * flat, rise, cos * flat);
        // Made from the yaw alone, so that it exists at the poles too.
        let right = Vec3::new(cos, 0.0, -sin);
        (right, back.cross(right), back)
    }

    pub fn eye(&self) -> Vec3 {
        self.pivot + self.axes().2 * self.distance
    }

    /// World to clip space of wgpu, with the depth 1 at the near plane and 0 at infinity.
    pub fn view_projection(&self, aspect: f32) -> Mat4 {
        let (right, up, back) = self.axes();
        let eye = self.eye();
        let row = |axis: Vec3| axis.extend(-axis.dot(eye));
        let view = Mat4::from_cols(row(right), row(up), row(back), Vec4::W).transpose();
        let scale = 1.0 / (self.fov * 0.5).tan();
        let near = self.distance / 1000.0;
        let projection = Mat4::from_cols(
            Vec4::new(scale / aspect.max(1e-3), 0.0, 0.0, 0.0),
            Vec4::new(0.0, scale, 0.0, 0.0),
            Vec4::new(0.0, 0.0, 0.0, -1.0),
            Vec4::new(0.0, 0.0, near, 0.0),
        );
        projection * view
    }

    /// Through a place in a view of this size, both in pixels from the upper left.
    pub fn ray(&self, at: Vec2, size: Vec2) -> Ray {
        let half = (self.fov * 0.5).tan();
        let size = size.max(Vec2::ONE);
        let x = (at.x * 2.0 - size.x) / size.y * half;
        let y = (size.y - at.y * 2.0) / size.y * half;
        let (right, up, back) = self.axes();
        Ray {
            origin: self.eye(),
            direction: (right * x + up * y - back).normalize(),
        }
    }

    /// Where a ray of this camera meets the plane through the pivot that faces the eye.
    pub fn on_pivot_plane(&self, ray: &Ray) -> Vec3 {
        let back = self.axes().2;
        let along = -ray.direction.dot(back);
        ray.origin + ray.direction * (self.distance / along.max(1e-3))
    }
}

impl Scene {
    /// The first point of a triangle on the ray, which is in the axes of the file. Looks at every
    /// triangle, so it is for a click and not for each movement.
    pub fn hit(&self, ray: &Ray) -> Option<Vec3> {
        let mut nearest = f32::INFINITY;
        for node in &self.nodes {
            let back = node.world.inverse();
            if !back.is_finite() {
                continue;
            }
            // Not normalized, so distances along it are those of the scene.
            let origin = back.transform_point3(ray.origin);
            let direction = back.transform_vector3(ray.direction);
            for mesh in node.meshes.iter().filter_map(|mesh| self.meshes.get(*mesh)) {
                if mesh.topology != Topology::Triangles {
                    continue;
                }
                let at = |index: u32| Vec3::from_array(mesh.positions[index as usize]);
                for corners in mesh.indices.as_chunks::<3>().0 {
                    let (a, b, c) = (at(corners[0]), at(corners[1]), at(corners[2]));
                    if let Some(far) = triangle(origin, direction, a, b - a, c - a) {
                        nearest = nearest.min(far);
                    }
                }
            }
        }
        nearest
            .is_finite()
            .then(|| ray.origin + ray.direction * nearest)
    }
}

/// Moeller and Trumbore, for both sides.
fn triangle(origin: Vec3, direction: Vec3, a: Vec3, ab: Vec3, ac: Vec3) -> Option<f32> {
    let p = direction.cross(ac);
    let det = ab.dot(p);
    if det == 0.0 {
        return None;
    }
    let from = origin - a;
    let u = from.dot(p) / det;
    let q = from.cross(ab);
    let v = direction.dot(q) / det;
    let far = ac.dot(q) / det;
    (u >= 0.0 && v >= 0.0 && u + v <= 1.0 && far > 0.0).then_some(far)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: Vec2 = Vec2::new(800.0, 600.0);

    /// In pixels from the upper left.
    fn project(camera: &Orbit, point: Vec3) -> Vec2 {
        let clip = camera.view_projection(SIZE.x / SIZE.y) * point.extend(1.0);
        let place = Vec2::new(clip.x, -clip.y) / clip.w;
        assert!(clip.z > 0.0 && clip.z < clip.w, "{clip}");
        (place + 1.0) * 0.5 * SIZE
    }

    #[test]
    fn the_front_is_not_mirrored() {
        let mut camera = Orbit {
            yaw: 0.0,
            pitch: 0.0,
            ..Orbit::default()
        };
        camera.frame(Vec3::ZERO, 1.0, SIZE.x / SIZE.y);
        let middle = SIZE * 0.5;
        assert!(project(&camera, Vec3::ZERO).distance(middle) < 1e-3);
        assert!(project(&camera, Vec3::X).x > middle.x);
        assert!(project(&camera, Vec3::Y).y < middle.y);
    }

    #[test]
    fn rays_go_through_their_pixel() {
        let mut camera = Orbit::default();
        camera.frame(Vec3::new(1.0, 2.0, 3.0), 2.0, SIZE.x / SIZE.y);
        let at = Vec2::new(123.0, 456.0);
        let point = camera.on_pivot_plane(&camera.ray(at, SIZE));
        assert!(project(&camera, point).distance(at) < 0.1);
        camera.dolly(3.0, point);
        assert!(project(&camera, point).distance(at) < 0.1);
    }

    #[test]
    fn a_drag_takes_the_model_along() {
        let mut camera = Orbit::default();
        camera.frame(Vec3::ZERO, 1.0, SIZE.x / SIZE.y);
        let before = project(&camera, Vec3::ZERO);
        camera.pan(Vec2::new(30.0, -20.0), SIZE.y);
        let after = project(&camera, Vec3::ZERO);
        assert!((after - before).distance(Vec2::new(30.0, -20.0)) < 0.1);

        let mut camera = Orbit::default();
        let front = camera.axes().2;
        let before = project(&camera, front);
        camera.turn(Vec2::new(10.0, 10.0), SIZE.y);
        let after = project(&camera, front);
        assert!(after.x > before.x && after.y > before.y);
    }
}
