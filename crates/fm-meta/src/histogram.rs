use fm_core::{PixelBuf, PixelFormat};

pub const BINS: usize = 128;
/// Enough for a smooth curve. Larger pictures are read in steps.
const MOST_PIXELS: u64 = 1 << 20;

/// How often each brightness occurs, from black to white and as a part of the highest value.
/// `None` for formats whose values have no such range.
pub fn histogram(pixels: &PixelBuf) -> Option<Vec<f32>> {
    let (channels, wide) = match pixels.format {
        PixelFormat::Rgba8 => (4, false),
        PixelFormat::Gray8 => (1, false),
        PixelFormat::Rgba16 => (4, true),
        PixelFormat::Gray16 => (1, true),
        _ => return None,
    };
    let all = u64::from(pixels.width) * u64::from(pixels.height);
    let step = all.div_ceil(MOST_PIXELS).isqrt().max(1) as usize + usize::from(all > MOST_PIXELS);
    let bytes = if wide { 2 } else { 1 };
    let mut counts = [0u64; BINS];
    for y in (0..pixels.height).step_by(step) {
        let row = pixels.row(y);
        for pixel in row.chunks_exact(channels * bytes).step_by(step) {
            let value = |channel: usize| {
                if wide {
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
