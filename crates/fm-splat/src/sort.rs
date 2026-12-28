//! From back to front, on the processor. The bits of a positive float grow with its value, so the
//! upper 16 of their range are a key that is finer where the camera is near. One pass over a table
//! of 65,536 counts puts everything in its place.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use fm_model::glam::Vec3;

/// Position and opacity of the splats of a part.
pub(crate) type Places = Arc<[[f32; 4]]>;

const KEYS: usize = 1 << 16;
/// Splats between two looks at the flag.
const CHECK_EVERY: usize = 1 << 15;

/// How the splats are looked at, in the axes of the file.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Sight {
    pub eye: Vec3,
    pub forward: Vec3,
    /// Nothing nearer is drawn. `None` without perspective, where everything is.
    pub near: Option<f32>,
}

/// Memory that is used again for the next order.
#[derive(Default)]
pub(crate) struct Sorter {
    depths: Vec<f32>,
    starts: Vec<u32>,
    pub order: Vec<u32>,
}

impl Sorter {
    /// Fills `order` with the numbers of all splats that can be seen, the farthest first. Those at the
    /// same depth stay in the order of the file. Returns false when `stop` was set.
    pub fn sort(&mut self, parts: &[Places], sight: &Sight, stop: &AtomicBool) -> bool {
        let count = parts.iter().map(|part| part.len()).sum();
        self.depths.clear();
        self.depths.reserve(count);
        let near = sight.near.unwrap_or(f32::NEG_INFINITY);
        let away = sight.eye.dot(sight.forward);
        let [x, y, z] = sight.forward.to_array();
        let (mut low, mut high) = (f32::INFINITY, f32::NEG_INFINITY);
        for part in parts {
            if stop.load(Ordering::Relaxed) {
                return false;
            }
            self.depths.extend(part.iter().map(|place| {
                let depth = place[0] * x + place[1] * y + place[2] * z - away;
                if depth > near && place[3] > 0.0 && depth < f32::INFINITY {
                    low = low.min(depth);
                    high = high.max(depth);
                    depth
                } else {
                    f32::NAN
                }
            }));
        }
        self.order.clear();
        if low > high {
            return true;
        }
        // Without perspective all depths count the same: twice as far as the range is long there is
        // nearly no difference in the steps.
        let from = match sight.near {
            Some(_) => 0.0,
            None => low - (high - low).max(f32::MIN_POSITIVE),
        };
        let bits = |depth: f32| (depth - from).to_bits();
        let (first, last) = (bits(low), bits(high));
        let shift = (last - first).checked_ilog2().unwrap_or(0).saturating_sub(15);
        let key = |depth: f32| KEYS - 1 - ((bits(depth) - first) >> shift) as usize;

        self.starts.clear();
        self.starts.resize(KEYS, 0);
        for depths in self.depths.chunks(CHECK_EVERY) {
            if stop.load(Ordering::Relaxed) {
                return false;
            }
            for depth in depths.iter().filter(|depth| !depth.is_nan()) {
                self.starts[key(*depth)] += 1;
            }
        }
        let mut sum = 0;
        for start in &mut self.starts {
            sum += std::mem::replace(start, sum);
        }
        self.order.resize(sum as usize, 0);
        for (number, depths) in self.depths.chunks(CHECK_EVERY).enumerate() {
            if stop.load(Ordering::Relaxed) {
                return false;
            }
            let first = number * CHECK_EVERY;
            for (at, depth) in depths.iter().enumerate() {
                if !depth.is_nan() {
                    let start = &mut self.starts[key(*depth)];
                    self.order[*start as usize] = (first + at) as u32;
                    *start += 1;
                }
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Not quite random numbers from 0 to 1.
    fn numbers(count: usize) -> impl Iterator<Item = f32> {
        let mut state = 0x2545_f491_u32;
        (0..count).map(move |_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (state >> 8) as f32 / 16_777_216.0
        })
    }

    fn sorted(places: &[[f32; 4]], sight: &Sight) -> Vec<u32> {
        let parts: Vec<Places> = places.chunks(1000).map(Arc::from).collect();
        let mut sorter = Sorter::default();
        assert!(sorter.sort(&parts, sight, &AtomicBool::new(false)));
        sorter.order
    }

    #[test]
    fn far_splats_come_first() {
        let values: Vec<f32> = numbers(30_000).collect();
        let places: Vec<[f32; 4]> = values
            .as_chunks::<3>()
            .0
            .iter()
            .map(|[x, y, z]| [x * 20.0 - 10.0, y * 20.0 - 10.0, z * 200.0 - 20.0, 1.0])
            .collect();
        let eye = Vec3::new(0.5, 0.0, -1.0);
        for (near, count) in [(Some(0.1), 8000..10_000), (None, 10_000..10_001)] {
            let sight = Sight {
                eye,
                forward: Vec3::new(0.0, 0.6, 0.8),
                near,
            };
            let order = sorted(&places, &sight);
            assert!(count.contains(&order.len()), "{}", order.len());
            let depth = |splat: u32| {
                let [x, y, z, _] = places[splat as usize];
                (Vec3::new(x, y, z) - eye).dot(sight.forward)
            };
            for pair in order.windows(2) {
                let (far, close) = (depth(pair[0]), depth(pair[1]));
                // A step of the keys: relative with perspective, of the whole range without.
                let step = match near {
                    Some(_) => close * 0.001,
                    None => 0.01,
                };
                assert!(far >= close - step, "{far} before {close}");
            }
            let mut all = order.clone();
            all.sort_unstable();
            all.dedup();
            assert_eq!(all.len(), order.len(), "one came twice");
        }
    }

    #[test]
    fn what_cannot_be_seen_is_left_out() {
        let sight = Sight {
            eye: Vec3::ZERO,
            forward: Vec3::Z,
            near: Some(0.5),
        };
        let places = [
            [0.0, 0.0, 2.0, 1.0],
            [0.0, 0.0, 0.4, 1.0],
            [0.0, 0.0, 3.0, 0.0],
            [0.0, 0.0, 9.0, 0.5],
            [0.0, 0.0, 2.0, 1.0],
        ];
        assert_eq!(sorted(&places, &sight), [3, 0, 4]);
        assert!(sorted(&places[1..2], &sight).is_empty());
        assert!(sorted(&[], &sight).is_empty());
        // All at one depth.
        let sight = Sight { near: None, ..sight };
        assert_eq!(sorted(&places[..1], &sight), [0]);
    }

    #[test]
    fn a_sort_can_be_stopped() {
        let parts: [Places; 1] = [Arc::from([[0.0, 0.0, 1.0, 1.0]])];
        let sight = Sight {
            eye: Vec3::ZERO,
            forward: Vec3::Z,
            near: None,
        };
        assert!(!Sorter::default().sort(&parts, &sight, &AtomicBool::new(true)));
    }
}
