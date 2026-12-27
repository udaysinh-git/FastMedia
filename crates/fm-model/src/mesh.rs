//! Steps that several loaders share.

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

use glam::Vec3;

/// For keys of a few integers. The one of the standard library takes most of the time of a load.
#[derive(Default)]
pub struct Mixer(u64);

impl Hasher for Mixer {
    fn finish(&self) -> u64 {
        // The table uses the upper and the lower bits.
        self.0 ^ self.0 >> 29
    }

    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.write_u64((*byte).into());
        }
    }

    fn write_u32(&mut self, value: u32) {
        self.write_u64(value.into());
    }

    fn write_u64(&mut self, value: u64) {
        self.0 = (self.0.rotate_left(23) ^ value).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }

    fn write_usize(&mut self, value: usize) {
        self.write_u64(value as u64);
    }
}

pub type FastMap<K, V> = HashMap<K, V, BuildHasherDefault<Mixer>>;

/// Gives equal positions one index.
#[derive(Default)]
pub struct Welder {
    known: FastMap<[u32; 3], u32>,
    pub positions: Vec<[f32; 3]>,
}

impl Welder {
    pub fn add(&mut self, position: [f32; 3]) -> u32 {
        // -0 and 0 are the same place.
        let key = position.map(|value| (value + 0.0).to_bits());
        *self.known.entry(key).or_insert_with(|| {
            self.positions.push(position);
            self.positions.len() as u32 - 1
        })
    }
}

/// Smooth normals for a surface without any. A vertex on an edge sharper than 35 degrees gets the
/// normal 0, so its triangles are shaded flat.
pub fn normals(positions: &[[f32; 3]], indices: &[u32]) -> Vec<[f32; 3]> {
    const SHARP: f32 = 0.819;
    let at = |index: u32| {
        positions
            .get(index as usize)
            .map_or(Vec3::ZERO, |position| Vec3::from_array(*position))
    };
    // Its length is twice the area, so large triangles count for more.
    let face = |corners: &[u32]| {
        let [a, b, c] = [0, 1, 2].map(|corner| at(corners[corner]));
        (b - a).cross(c - a)
    };
    let mut sums = vec![Vec3::ZERO; positions.len()];
    for corners in indices.as_chunks::<3>().0 {
        let normal = face(corners);
        for corner in corners {
            if let Some(sum) = sums.get_mut(*corner as usize) {
                *sum += normal;
            }
        }
    }
    for sum in &mut sums {
        *sum = sum.normalize_or_zero();
    }
    let mut normals: Vec<[f32; 3]> = sums.iter().map(Vec3::to_array).collect();
    for corners in indices.as_chunks::<3>().0 {
        let normal = face(corners).normalize_or_zero();
        if normal == Vec3::ZERO {
            continue;
        }
        for corner in corners {
            let corner = *corner as usize;
            if sums.get(corner).is_some_and(|sum| sum.dot(normal) < SHARP) {
                normals[corner] = [0.0; 3];
            }
        }
    }
    normals
}

/// Splits a polygon into triangles around its first corner.
pub fn fan(corners: &[u32], out: &mut Vec<u32>) {
    for pair in corners.windows(2).skip(1) {
        out.extend([corners[0], pair[0], pair[1]]);
    }
}

/// 0 to 1 as 16 bits.
pub fn unorm(value: f32) -> u16 {
    (value.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16
}

/// Undoes the curve of sRGB.
pub fn linear(value: f32) -> f32 {
    let value = value.clamp(0.0, 1.0);
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}
