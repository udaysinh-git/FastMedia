use fm_core::{PixelBuf, PixelFormat};

pub const BINS: usize = 128;
/// Enough for a smooth curve. Larger pictures are read in steps.
const MOST_PIXELS: u64 = 1 << 20;

/// Linear light as the sRGB curve stores it with 8 bits. Everything above white counts as white.
fn level(light: f32) -> u32 {
    let encoded = if light <= 0.003_130_8 {
        light * 12.92
    } else {
        1.055 * light.powf(1.0 / 2.4) - 0.055
    };
    // The cast turns what is below 0 or not a number into 0.
    (encoded * 255.0).round().min(255.0) as u32
}

/// A half float that is not negative. Steps below 2^-14 do not matter for 8 bits.
fn half(bits: u16) -> f32 {
    if !(0x400..0x8000).contains(&bits) {
        return 0.0;
    }
    f32::from_bits((u32::from(bits) << 13) + (112 << 23))
}

/// How often each brightness occurs, from black to white and as a part of the highest value.
/// `None` for formats whose values have no such range.
pub fn histogram(pixels: &PixelBuf) -> Option<Vec<f32>> {
    let (channels, wide) = match pixels.format {
        PixelFormat::Rgba8 => (4, false),
        PixelFormat::Gray8 => (1, false),
        PixelFormat::Rgba16 => (4, true),
        PixelFormat::Gray16 => (1, true),
        PixelFormat::Rgba16F => (4, true),
        PixelFormat::GrayF32 => (1, true),
        _ => return None,
    };
    let is_half = pixels.format == PixelFormat::Rgba16F;
    let is_float = pixels.format == PixelFormat::GrayF32;
    let all = u64::from(pixels.width) * u64::from(pixels.height);
    let step = all.div_ceil(MOST_PIXELS).isqrt().max(1) as usize + usize::from(all > MOST_PIXELS);
    let bytes = match (is_float, wide) {
        (true, _) => 4,
        (_, true) => 2,
        _ => 1,
    };
    let mut counts = [0u64; BINS];
    for y in (0..pixels.height).step_by(step) {
        let row = pixels.row(y);
        for pixel in row.chunks_exact(channels * bytes).step_by(step) {
            let value = |channel: usize| {
                if is_float {
                    let bytes = [pixel[0], pixel[1], pixel[2], pixel[3]];
                    level(f32::from_ne_bytes(bytes))
                } else if is_half {
                    let at = channel * 2;
                    level(half(u16::from_ne_bytes([pixel[at], pixel[at + 1]])))
                } else if wide {
                    let at = channel * 2;
                    u32::from(u16::from_ne_bytes([pixel[at], pixel[at + 1]]) >> 8)
                } else {
                    u32::from(pixel[channel])
                }
            };
            let light = if channels == 1 {
                value(0)
            } else {
                (value(0) * 54 + value(1) * 183 + value(2) * 19) >> 8
            };
            counts[light as usize * BINS / 256] += 1;
        }
    }
    // A plain background would press everything else flat, so the two ends do not set the height.
    let inner = counts[1..BINS - 1].iter().copied().max().unwrap_or(0);
    let most = if inner > 0 {
        inner
    } else {
        counts.iter().copied().max()?
    };
    let most = most.max(1) as f32;
    Some(
        counts
            .iter()
            .map(|count| (*count as f32 / most).min(1.0))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use fm_core::{Alpha, Size};

    use super::*;

    #[test]
    fn floats_have_a_histogram_too() {
        // 0.5 of the light is level 188 of 255. The last pixel is brighter than white.
        for (format, bytes) in [
            (
                PixelFormat::GrayF32,
                [0.5_f32, 0.5, 9.0].map(f32::to_ne_bytes).concat(),
            ),
            (
                PixelFormat::Rgba16F,
                [[0x3800_u16; 4], [0x3800; 4], [0x4880; 4]]
                    .as_flattened()
                    .iter()
                    .flat_map(|v| v.to_ne_bytes())
                    .collect(),
            ),
        ] {
            let mut pixels = PixelBuf::new(format, Size::new(3, 1), Alpha::Opaque).unwrap();
            pixels.bytes_mut().copy_from_slice(&bytes);
            let counts = histogram(&pixels).unwrap();
            assert_eq!(
                (counts[188 / 2], counts[BINS - 1]),
                (1.0, 0.5),
                "{format:?}"
            );
        }
    }
}
