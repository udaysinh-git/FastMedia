use glam::Vec3;

use crate::Ray;

/// Splats that are asked. More of them would not change the answer.
const SAMPLE: usize = 1 << 16;
/// Weaker ones are mist.
const SEEN: f32 = 0.1;

/// Where most of the splats are. A capture has a few very far from everything, and often a wide sky,
/// so the box around all of them says nothing about where to look.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Extent {
    pub middle: Vec3,
    pub radius: f32,
}

impl Extent {
    /// `places` have the opacity behind the position. `count` is how many there are.
    pub fn of(places: impl Iterator<Item = [f32; 4]> + Clone, count: usize) -> Option<Self> {
        let step = count.div_ceil(SAMPLE).max(1);
        let sample = |least: f32| -> Vec<Vec3> {
            let seen = places.clone().step_by(step);
            let seen = seen.filter(|place| place[3] > least);
            seen.map(|[x, y, z, _]| Vec3::new(x, y, z)).collect()
        };
        let mut points = sample(SEEN);
        if points.is_empty() {
            points = sample(0.0);
        }
        let mut middle = Vec3::ZERO;
        for axis in 0..3 {
            let mut sides: Vec<f32> = points.iter().map(|point| point[axis]).collect();
            middle[axis] = part_of(&mut sides, 0.5)?;
        }
        let mut far: Vec<f32> = points.iter().map(|point| point.distance(middle)).collect();
        let most = part_of(&mut far, 0.98)?;
        let half = part_of(&mut far, 0.5)?;
        // A few splats at one place have no size.
        let radius = most.min(half * 2.0).max(most * 0.01);
        Some(Self { middle, radius })
    }
}

/// The value with this part of the others below it.
fn part_of(values: &mut [f32], part: f32) -> Option<f32> {
    let at = (values.len().checked_sub(1)? as f32 * part) as usize;
    Some(*values.select_nth_unstable_by(at, f32::total_cmp).1)
}

/// How far along the ray the first splats are that hide what is behind them. A splat counts when its
/// middle is within `width`, and `spread` more for each unit of the way.
pub fn depth_of_pick(
    places: impl Iterator<Item = [f32; 4]>,
    ray: &Ray,
    width: f32,
    spread: f32,
) -> Option<f32> {
    let near = places.filter_map(|[x, y, z, opacity]| {
        let from = Vec3::new(x, y, z) - ray.origin;
        let along = from.dot(ray.direction);
        let beside = width + spread * along;
        let is_near = along > 0.0 && from.length_squared() - along * along < beside * beside;
        (is_near && opacity > 0.0).then_some((along, opacity))
    });
    let mut near: Vec<(f32, f32)> = near.collect();
    near.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    let all: f32 = near.iter().map(|(_, opacity)| opacity).sum();
    // One solid splat, or half of the mist where there is nothing solid.
    let enough = (all * 0.5).min(1.0);
    let mut sum = 0.0;
    let found = near.into_iter().find(|(_, opacity)| {
        sum += opacity;
        sum >= enough
    });
    found.map(|(along, _)| along)
}
