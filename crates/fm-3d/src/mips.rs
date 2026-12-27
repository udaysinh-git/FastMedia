//! Smaller versions of a texture, made on the worker thread that uploads it.

use std::sync::LazyLock;

/// Linear light for each sRGB value, 65535 is 1.
static TO_LINEAR: LazyLock<[u16; 256]> = LazyLock::new(|| {
    std::array::from_fn(|value| {
        let value = value as f32 / 255.0;
        let linear = if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        };
        (linear * 65535.0 + 0.5) as u16
    })
});

/// The way back, for the upper 12 bits.
static TO_SRGB: LazyLock<Vec<u8>> = LazyLock::new(|| {
    let encode = |value: usize| {
        let value = (value as f32 + 0.5) / 4096.0;
        let encoded = if value <= 0.003_130_8 {
            value * 12.92
        } else {
            1.055 * value.powf(1.0 / 2.4) - 0.055
        };
        (encoded * 255.0 + 0.5) as u8
    };
    (0..4096).map(encode).collect()
});

pub fn level_count(width: u32, height: u32) -> u32 {
    width.max(height).max(1).ilog2() + 1
}

/// Halves RGBA pixels, each new one the average of up to four. Colours are averaged as light.
pub fn half(pixels: &[u8], [width, height]: [u32; 2], is_color: bool) -> (Vec<u8>, [u32; 2]) {
    let size = [(width / 2).max(1), (height / 2).max(1)];
    let row = width as usize * 4;
    let mut out = Vec::with_capacity(size[0] as usize * size[1] as usize * 4);
    let (to_linear, to_srgb) = (&*TO_LINEAR, &*TO_SRGB);
    for y in 0..size[1] as usize {
        let below = (y * 2 + 1).min(height as usize - 1);
        let rows = [&pixels[y * 2 * row..][..row], &pixels[below * row..][..row]];
        for x in 0..size[0] as usize {
            let (left, right) = (x * 8, (x * 2 + 1).min(width as usize - 1) * 4);
            for channel in 0..4 {
                let four = rows.map(|row| [row[left + channel], row[right + channel]]);
                let four = four.as_flattened();
                out.push(if is_color && channel < 3 {
                    let sum: u32 = four.iter().map(|v| u32::from(to_linear[*v as usize])).sum();
                    to_srgb[(sum >> 6) as usize]
                } else {
                    let sum: u32 = four.iter().map(|value| u32::from(*value)).sum();
                    ((sum + 2) / 4) as u8
                });
            }
        }
    }
    (out, size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halves_keep_flat_colours() {
        for value in [0, 1, 12, 128, 200, 255] {
            let pixels = [value; 5 * 3 * 4];
            let (small, size) = half(&pixels, [5, 3], true);
            assert_eq!((size, small.len()), ([2, 1], 8));
            let far = small.iter().map(|new| new.abs_diff(value)).max();
            assert!(far <= Some(1), "{value} became {small:?}");
        }
        assert_eq!(level_count(5, 3), 3);
    }
}
