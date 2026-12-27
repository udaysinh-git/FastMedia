use fm_core::{Orientation, Size};
use glam::DVec2;

/// Where the picture lies in the window. `f64` keeps a pan exact on very large pictures.
///
/// M1.4 adds the maths: `fit`, `zoom_at`, `image_to_screen`, `screen_to_image`, clamping and the
/// rule that a picture at rest starts on a whole physical pixel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewTransform {
    /// Centre of the picture in physical pixels of the window.
    pub centre: DVec2,
    /// Physical pixels per pixel of the file at full resolution, whatever texture is drawn.
    pub zoom: f64,
    /// Orientation of the file combined with the turns and flips of the user.
    pub orient: Orientation,
    /// Radians, clockwise. Not zero only while editing.
    pub straighten: f64,
}

impl ViewTransform {
    /// Centres a picture in `viewport`, both in upright pixels.
    pub fn fit(_mode: FitMode, _picture: Size, viewport: Size) -> Self {
        Self {
            centre: DVec2::new(
                f64::from(viewport.width) / 2.0,
                f64::from(viewport.height) / 2.0,
            ),
            zoom: 1.0,
            orient: Orientation::Normal,
            straighten: 0.0,
        }
    }
}

/// The fit modes of the UI spec, section 6. They carry over from picture to picture.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
pub enum FitMode {
    /// One pixel of the picture is one physical pixel.
    Actual,
    /// Shrinks large pictures, small ones stay at 100%.
    #[default]
    Shrink,
    /// Small pictures grow too.
    All,
    /// Covers the window and crops what does not fit.
    Fill,
    Width,
    Height,
}
