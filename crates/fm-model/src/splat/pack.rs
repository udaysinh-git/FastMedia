use std::f32::consts::SQRT_2;

/// Words of a splat without its harmonics.
pub const BASE_WORDS: usize = 8;
/// Natural logarithms of the scales that can be told apart.
const SCALES: [f32; 2] = [-20.0, 12.0];
/// Harmonics can take a colour far out of the usual range and back.
const COLORS: [f32; 2] = [-4.0, 4.0];
/// The constant harmonic.
const FLAT: f32 = 0.282_094_8;
/// Larger places are no numbers any more once they are squared.
const FARTHEST: f32 = 1e15;

/// One splat, in the axes of the file.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Splat {
    pub position: [f32; 3],
    /// 0 to 1.
    pub opacity: f32,
    /// Natural logarithms of the standard deviations along its own axes.
    pub scale: [f32; 3],
    /// w, x, y, z. Any length.
    pub rotation: [f32; 4],
    /// In sRGB, without the harmonics.
    pub color: [f32; 3],
}

/// The colour of the constant harmonic.
pub(super) fn color(harmonic: [f32; 3]) -> [f32; 3] {
    harmonic.map(|value| 0.5 + FLAT * value)
}

pub(super) fn sigmoid(value: f32) -> f32 {
    1.0 / (1.0 + (-value).exp())
}

fn to_16([low, high]: [f32; 2], value: f32) -> u32 {
    let part = ((value - low) / (high - low)).clamp(0.0, 1.0);
    (part * 65535.0).round() as u32
}

fn from_16([low, high]: [f32; 2], value: u32) -> f32 {
    low + (high - low) * (value & 0xffff) as f32 / 65535.0
}

impl Splat {
    /// For the shader: the position and the opacity as they are, then the rotation, the scales and
    /// the colours with 16 bits each. A splat with a value that is no number cannot be seen.
    pub fn pack(&self) -> [u32; BASE_WORDS] {
        let is_near = self.position.iter().all(|side| side.abs() < FARTHEST);
        let numbers = self.scale.iter().chain(&self.rotation).chain(&self.color);
        if !is_near || !self.opacity.is_finite() || !numbers.copied().all(f32::is_finite) {
            return [0; BASE_WORDS];
        }
        let [x, y, z] = self.position.map(f32::to_bits);
        let [s0, s1, s2] = self.scale.map(|scale| to_16(SCALES, scale));
        let [r, g, b] = self.color.map(|color| to_16(COLORS, color));
        [
            x,
            y,
            z,
            self.opacity.clamp(0.0, 1.0).to_bits(),
            turn(self.rotation),
            s0 | s1 << 16,
            s2 | r << 16,
            g | b << 16,
        ]
    }

    /// The way back, for tests.
    pub fn unpack(words: &[u32; BASE_WORDS]) -> Self {
        let largest = (words[4] >> 30) as usize;
        let mut rotation = [0.0; 4];
        let mut rest = 1.0;
        let others = (0..4).filter(|index| *index != largest);
        for (place, index) in others.enumerate() {
            let value = (words[4] >> (20 - place * 10) & 1023) as f32;
            rotation[index] = (value - 512.0) / (511.0 * SQRT_2);
            rest -= rotation[index] * rotation[index];
        }
        rotation[largest] = rest.max(0.0).sqrt();
        Self {
            position: [words[0], words[1], words[2]].map(f32::from_bits),
            opacity: f32::from_bits(words[3]),
            scale: [words[5], words[5] >> 16, words[6]].map(|scale| from_16(SCALES, scale)),
            rotation,
            color: [words[6] >> 16, words[7], words[7] >> 16].map(|color| from_16(COLORS, color)),
        }
    }
}

/// The number of the largest part in two bits, and ten for each of the others.
fn turn(rotation: [f32; 4]) -> u32 {
    let length = rotation.iter().map(|part| part * part).sum::<f32>().sqrt();
    if length < 1e-12 || !length.is_finite() {
        return turn([1.0, 0.0, 0.0, 0.0]);
    }
    let mut largest = 0;
    for index in 1..4 {
        if rotation[index].abs() > rotation[largest].abs() {
            largest = index;
        }
    }
    // The negative one is the same rotation.
    let factor = rotation[largest].signum() / length * SQRT_2 * 511.0;
    let others = (0..4).filter(|index| *index != largest);
    others.fold(largest as u32, |word, index| {
        let value = (rotation[index] * factor).round().clamp(-511.0, 511.0);
        word << 10 | (value + 512.0) as u32
    })
}

/// Coefficients of each colour in these bands.
pub(super) const fn coefficients(degree: u8) -> usize {
    let side = degree as usize + 1;
    side * side - 1
}

/// The highest band for so many coefficients of each colour.
pub(super) fn degree(coefficients: usize) -> u8 {
    let fits = |degree: &u8| coefficients >= self::coefficients(*degree);
    (0..=super::MOST_DEGREE).rev().find(fits).unwrap_or(0)
}

/// Appends the harmonics of one splat, a byte for each. `at` has the coefficient and the colour.
pub(super) fn add_harmonics(out: &mut Vec<u32>, degree: u8, at: impl Fn(usize, usize) -> f32) {
    let mut bytes = [0_u8; super::MOST_DEGREE as usize * 16];
    for number in 0..coefficients(degree) {
        for color in 0..3 {
            let value = at(number, color).clamp(-1.0, 1.0);
            bytes[number * 3 + color] = (value * 127.0).round() as i8 as u8;
        }
    }
    let words = bytes[..usize::from(degree) * 16].as_chunks::<4>().0;
    out.extend(words.iter().map(|word| u32::from_le_bytes(*word)));
}

/// The way back, for tests. `words` are those of one splat.
pub fn unpack_harmonic(words: &[u32], coefficient: usize, color: usize) -> f32 {
    let at = coefficient * 3 + color;
    f32::from(words[at / 4].to_le_bytes()[at % 4] as i8) / 127.0
}
