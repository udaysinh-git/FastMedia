use std::path::{Path, PathBuf};
use std::{env, fs};

use fm_gpu::GpuContext;
use fm_gpu::wgpu::Backend;
use nv_flip::{DEFAULT_PIXELS_PER_DEGREE, FlipImageRgb8, FlipPool};

use crate::Image;

/// How far a picture may be from its reference.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Limit {
    /// Largest difference in any channel, in steps of 8 bits.
    Steps(u8),
    /// Mean of NVIDIA's perceptual difference, 0 to 1. Alpha may differ by one step.
    Flip(f32),
}

impl Limit {
    pub const EXACT: Self = Self::Steps(0);
    /// For everything that is filtered or shaded.
    pub const SHADED: Self = Self::Flip(0.01);
}

/// Returns what is wrong with `actual`, or nothing.
pub fn compare(actual: &Image, reference: &Image, limit: Limit) -> Result<(), String> {
    let size = |image: &Image| (image.width, image.height);
    if size(actual) != size(reference) {
        return Err(format!(
            "size {:?}, expected {:?}",
            size(actual),
            size(reference)
        ));
    }
    let most = |channels: std::ops::Range<usize>| {
        let pairs = actual.pixels.iter().zip(&reference.pixels).enumerate();
        pairs
            .map(|(index, (a, b))| {
                let steps = channels
                    .clone()
                    .map(|c| a[c].abs_diff(b[c]))
                    .max()
                    .unwrap_or(0);
                (steps, index)
            })
            .max_by_key(|&(steps, index)| (steps, std::cmp::Reverse(index)))
            .unwrap_or((0, 0))
    };
    let (channels, allowed) = match limit {
        Limit::Steps(steps) => (0..4, steps),
        Limit::Flip(_) => (3..4, 1),
    };
    let (steps, index) = most(channels);
    if steps > allowed {
        let (x, y) = (index as u32 % actual.width, index as u32 / actual.width);
        return Err(format!(
            "pixel ({x}, {y}) is {:?}, expected {:?} within {allowed}",
            actual.pixels[index], reference.pixels[index]
        ));
    }
    if let Limit::Flip(allowed) = limit {
        let mean = flip_mean(actual, reference);
        if mean.is_nan() || mean > allowed {
            return Err(format!("mean FLIP difference {mean}, allowed {allowed}"));
        }
    }
    Ok(())
}

fn flip_mean(actual: &Image, reference: &Image) -> f32 {
    let rgb = |image: &Image| {
        let bytes: Vec<u8> = image
            .pixels
            .iter()
            .flat_map(|&[r, g, b, _]| [r, g, b])
            .collect();
        FlipImageRgb8::with_data(image.width, image.height, &bytes)
    };
    let map = nv_flip::flip(&rgb(reference), &rgb(actual), DEFAULT_PIXELS_PER_DEGREE);
    FlipPool::from_image(&map).mean()
}

/// Compares with `tests/reference/<name>.png` of the crate at `manifest_dir`, or with
/// `<name>.warp.png`, `<name>.lavapipe.png` or `<name>.metal.png` where an adapter needs its own.
///
/// On a mismatch it writes the picture, the reference and their difference to
/// `target/gpu-test`, which CI uploads, and panics.
pub fn assert_reference(
    gpu: &GpuContext,
    manifest_dir: &str,
    name: &str,
    actual: &Image,
    limit: Limit,
) {
    let folder = Path::new(manifest_dir).join("tests/reference");
    let own = match gpu.caps.backend {
        Backend::Dx12 => "warp",
        Backend::Metal => "metal",
        _ => "lavapipe",
    };
    let own = folder.join(format!("{name}.{own}.png"));
    let path = if own.exists() {
        own
    } else {
        folder.join(format!("{name}.png"))
    };

    let reference = Image::load(&path);
    let problem = match &reference {
        Ok(reference) => compare(actual, reference, limit).err(),
        Err(error) => Some(format!("cannot read {}: {error}", path.display())),
    };
    let Some(problem) = problem else { return };
    let output = output_folder(manifest_dir);
    let save = |kind: &str, image: &Image| {
        let path = output.join(format!("{name}.{kind}.png"));
        if let Err(error) = fs::create_dir_all(&output).and_then(|()| image.save(&path)) {
            eprintln!("cannot write {}: {error}", path.display());
        }
    };
    save("actual", actual);
    if let Ok(reference) = &reference {
        save("reference", reference);
        if let Some(difference) = difference(actual, reference) {
            save("difference", &difference);
        }
    }
    panic!(
        "{name} on {}: {problem}. See {}",
        gpu.caps,
        output.display()
    );
}

/// Channel differences, eight times as strong to make small ones visible.
fn difference(a: &Image, b: &Image) -> Option<Image> {
    if (a.width, a.height) != (b.width, b.height) {
        return None;
    }
    let pixels = a.pixels.iter().zip(&b.pixels).map(|(a, b)| {
        let [r, g, b] = [0, 1, 2].map(|c| a[c].abs_diff(b[c]).saturating_mul(8));
        [r, g, b, 255]
    });
    Some(Image {
        width: a.width,
        height: a.height,
        pixels: pixels.collect(),
    })
}

fn output_folder(manifest_dir: &str) -> PathBuf {
    env::var_os("CARGO_TARGET_DIR")
        .map_or_else(
            || Path::new(manifest_dir).join("../../target"),
            PathBuf::from,
        )
        .join("gpu-test")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient() -> Image {
        Image::from_fn(64, 48, |x, y| [x as u8 * 4, y as u8 * 5, 90, 255])
    }

    #[test]
    fn steps_count_the_worst_channel_and_name_the_pixel() {
        let reference = gradient();
        let mut actual = reference.clone();
        actual.pixels[64 * 2 + 3][1] += 2;
        assert_eq!(compare(&actual, &reference, Limit::Steps(2)), Ok(()));
        let problem = compare(&actual, &reference, Limit::Steps(1)).unwrap_err();
        assert!(problem.starts_with("pixel (3, 2)"), "{problem}");
    }

    #[test]
    fn flip_allows_noise_and_catches_a_wrong_colour() {
        let reference = gradient();
        assert_eq!(compare(&reference, &reference, Limit::Flip(0.0)), Ok(()));
        let mut noisy = reference.clone();
        noisy.pixels[100][0] ^= 1;
        assert_eq!(compare(&noisy, &reference, Limit::SHADED), Ok(()));
        let mut wrong = reference.clone();
        wrong.pixels.iter_mut().for_each(|p| p.swap(0, 2));
        assert!(compare(&wrong, &reference, Limit::SHADED).is_err());
    }

    #[test]
    fn flip_checks_size_and_alpha_too() {
        let reference = gradient();
        let mut clear = reference.clone();
        clear.pixels[0][3] = 0;
        assert!(compare(&clear, &reference, Limit::SHADED).is_err());
        let small = Image::from_fn(8, 8, |_, _| [0; 4]);
        assert!(compare(&small, &reference, Limit::SHADED).is_err());
    }

    #[test]
    fn png_files_keep_every_pixel() {
        let folder = output_folder(env!("CARGO_MANIFEST_DIR"));
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join("round-trip.png");
        let image = Image::from_fn(5, 3, |x, y| [x as u8, y as u8, 200, 40 * x as u8]);
        image.save(&path).unwrap();
        assert_eq!(Image::load(&path).unwrap(), image);
        fs::remove_file(path).unwrap();
    }
}
