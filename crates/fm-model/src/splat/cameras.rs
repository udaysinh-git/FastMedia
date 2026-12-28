use std::path::Path;

use fm_core::Cancel;
use glam::{Mat4, Quat, Vec3};
use serde::Deserialize;

/// Longer lists are not from a capture.
const MOST_BYTES: u64 = 64 << 20;

/// From where a scene was captured, which is in `cameras.json` beside the files of a training.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cameras {
    /// The middle of what the cameras took for up, in the axes of the file.
    pub up: Vec3,
    /// Place and direction of the first one.
    pub first: (Vec3, Vec3),
}

#[derive(Deserialize)]
struct Camera {
    position: [f32; 3],
    /// Rows. The columns point to the right, down and ahead.
    rotation: [[f32; 3]; 3],
}

impl Cameras {
    /// Looks in the folder of the file, and at the top of the folders that a training makes.
    pub fn beside(file: &Path, cancel: &Cancel) -> Option<Self> {
        let folder = file.parent()?;
        let training = folder
            .parent()
            .filter(|above| above.ends_with("point_cloud"));
        let folders = [Some(folder), training.and_then(Path::parent)];
        folders.into_iter().flatten().find_map(|folder| {
            let bytes =
                crate::files::read(&folder.join("cameras.json"), MOST_BYTES, cancel).ok()?;
            Self::read(&bytes)
        })
    }

    pub fn read(bytes: &[u8]) -> Option<Self> {
        let cameras: Vec<Camera> = serde_json::from_slice(bytes).ok()?;
        let axis = |camera: &Camera, side: usize| {
            Vec3::from_array(camera.rotation.map(|row| row[side])).normalize_or_zero()
        };
        let up: Vec3 = cameras.iter().map(|camera| -axis(camera, 1)).sum();
        let first = cameras.first()?;
        let (eye, ahead) = (Vec3::from_array(first.position), axis(first, 2));
        let is_clear = up.length() > 0.2 * cameras.len() as f32;
        let is_known = is_clear && eye.is_finite() && ahead.length() > 0.5;
        is_known.then(|| Self {
            up: up.normalize(),
            first: (eye, ahead),
        })
    }

    /// Turns the axes of the file so that the cameras stand upright.
    pub fn to_y_up(&self) -> Mat4 {
        // Over the back first when it is upside down, so that the rest is a small turn.
        let flip = if self.up.y < 0.0 {
            Quat::from_rotation_x(std::f32::consts::PI)
        } else {
            Quat::IDENTITY
        };
        Mat4::from_quat(Quat::from_rotation_arc((flip * self.up).normalize(), Vec3::Y) * flip)
    }
}
