use std::fmt;
use std::sync::Arc;

use moxcms::{ColorProfile, DataColorSpace, Layout, TransformF32Executor, TransformOptions};

use crate::{ColorError, source};

/// Turns pixels of cyan, magenta, yellow and black into Display P3 with the profile of their file.
/// Print has colours outside sRGB, mostly cyan and green, and P3 keeps nearly all of them.
#[derive(Clone)]
pub struct Ink(Arc<TransformF32Executor>);

const BLOCK: usize = 64;

impl Ink {
    /// `profile` is an ICC profile for CMYK.
    pub fn new(profile: &[u8]) -> Result<Self, ColorError> {
        let damaged = |e: moxcms::CmsError| ColorError::Damaged(e.to_string());
        let profile = ColorProfile::new_from_slice(profile).map_err(damaged)?;
        if profile.color_space != DataColorSpace::Cmyk {
            let detail = format!("{:?} profile", profile.color_space);
            return Err(ColorError::Unsupported(detail));
        }
        let mut display = ColorProfile::new_display_p3();
        display.cicp = None;
        let options = TransformOptions {
            rendering_intent: source::intent(&profile),
            ..TransformOptions::default()
        };
        // Four inks take the place of red, green, blue and alpha.
        let transform = profile.create_transform_f32(Layout::Rgba, &display, Layout::Rgba, options);
        transform.map(Self).map_err(damaged)
    }

    /// Each pixel holds its inks, where 1 is full ink, and then red, green, blue and 1.
    pub fn convert(&self, pixels: &mut [[f32; 4]]) {
        for pixels in pixels.chunks_mut(BLOCK) {
            let mut inks = [[0.0; 4]; BLOCK];
            let inks = &mut inks[..pixels.len()];
            for (ink, pixel) in inks.iter_mut().zip(&*pixels) {
                *ink = pixel.map(|v| v.clamp(0.0, 1.0));
            }
            // It fails only for slices of different lengths.
            let done = { &self.0 }.transform(inks.as_flattened(), pixels.as_flattened_mut());
            debug_assert!(done.is_ok(), "{done:?}");
            for pixel in pixels {
                *pixel = [
                    pixel[0].clamp(0.0, 1.0),
                    pixel[1].clamp(0.0, 1.0),
                    pixel[2].clamp(0.0, 1.0),
                    1.0,
                ];
            }
        }
    }
}

impl fmt::Debug for Ink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Ink")
    }
}
