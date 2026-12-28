//! Where the texels of a picture lie on screen, and which filter that asks for.

use fm_core::{Orientation, Size, SurfaceStage};
use fm_gpu::Rect;
use glam::{DAffine2, DMat2, DVec2};

use crate::transform::{extent, round_corner};
use crate::{CanvasPicture, Enlarge, ViewTransform};

/// From here on pixels are squares.
const SHARP_ZOOM: f64 = 4.0;
const GRID_ZOOM: f64 = 8.0;
/// Below these two the change fades in over this much zoom, or it would pop in the middle of a
/// zoom animation.
const FADE: f64 = 0.5;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Filter {
    /// One texel per physical pixel.
    Exact,
    /// Trilinear at this level.
    Mips(f64),
    /// From 0 for Catmull-Rom to 1 for square pixels.
    Enlarge(f64),
}

#[derive(Clone, Copy, Debug)]
pub struct Place {
    /// Physical pixels of the window to texels.
    pub texels: DAffine2,
    pub filter: Filter,
    /// Strength of the pixel grid, 0 to 1.
    pub grid: f64,
    /// The box around the picture in physical pixels: top left and bottom right.
    pub bounds: [DVec2; 2],
}

impl Place {
    /// `texture` is the stored size of the texture that is drawn.
    pub fn new(
        view: &ViewTransform,
        picture: &CanvasPicture,
        texture: Size,
        at_rest: bool,
        enlarge: Enlarge,
    ) -> Self {
        let shown = picture.shown_size(view.orient);
        let mut size = extent(shown) * view.zoom;
        let mut centre = view.centre;
        let snapped = snaps(view, at_rest);
        if snapped {
            if view.zoom < 1.0 {
                // The decoder makes the fitted picture in whole pixels as well.
                size = size.round().max(DVec2::ONE);
            }
            centre = round_corner(centre - size / 2.0) + size / 2.0;
        }

        // Window to the upright picture, 0 to 1, then to the texture.
        let upright = DAffine2::from_translation(DVec2::splat(0.5))
            * DAffine2::from_scale(size.recip())
            * DAffine2::from_mat2(view.rotation().transpose())
            * DAffine2::from_translation(-centre);
        let mut stored = to_stored(view.orient);
        if matches!(picture.key.stage, SurfaceStage::Thumb(_)) {
            // Thumbnails are upright already.
            stored = to_stored(picture.orientation).inverse() * stored;
        }
        let texels = DAffine2::from_scale(extent(texture)) * stored * upright;

        let per_pixel = texels_per_pixel(&texels);
        let full = picture.orientation.apply(picture.full_size) == texture;
        let fade = |from: f64| ((view.zoom - from + FADE) / FADE).clamp(0.0, 1.0);
        let filter = if snapped && (per_pixel - 1.0).abs().max_element() < 1e-9 {
            Filter::Exact
        } else if per_pixel.max_element() > 1.0 + 1e-6 {
            Filter::Mips(per_pixel.max_element().log2())
        } else {
            // The texels of a reduced texture are not the pixels of the file.
            Filter::Enlarge(match enlarge {
                Enlarge::Auto if full => fade(SHARP_ZOOM),
                Enlarge::Sharp if full => 1.0,
                _ => 0.0,
            })
        };
        let turned = view.rotation();
        let half = ((turned.x_axis * size.x).abs() + (turned.y_axis * size.y).abs()) / 2.0;
        Self {
            texels,
            filter,
            grid: if full { fade(GRID_ZOOM) } else { 0.0 },
            bounds: [centre - half, centre + half],
        }
    }

    /// The part of the target to draw: left, top, right and bottom in whole pixels. `None` when the
    /// picture is out of sight.
    pub fn visible(&self, viewport: Rect, target: [u32; 2]) -> Option<[f64; 4]> {
        let corner = DVec2::new(viewport.x.into(), viewport.y.into());
        let far = corner + DVec2::new(viewport.width.into(), viewport.height.into());
        let target = DVec2::new(target[0].into(), target[1].into());
        let low = self.bounds[0].max(corner).max(DVec2::ZERO).floor();
        let high = self.bounds[1].min(far).min(target).ceil();
        let seen = high.x > low.x && high.y > low.y;
        seen.then_some([low.x, low.y, high.x, high.y])
    }
}

/// At 100% the picture always lies on whole pixels, else only at rest.
pub fn snaps(view: &ViewTransform, at_rest: bool) -> bool {
    view.straighten == 0.0 && (at_rest || (view.zoom - 1.0).abs() < 1e-9)
}

/// Along the width and the height of the texture.
pub fn texels_per_pixel(texels: &DAffine2) -> DVec2 {
    let DMat2 { x_axis, y_axis } = texels.matrix2;
    DVec2::new(x_axis.x.hypot(y_axis.x), x_axis.y.hypot(y_axis.y))
}

/// [`Orientation::to_stored`] as a matrix.
fn to_stored(orient: Orientation) -> DAffine2 {
    let point = |corner| {
        let [x, y] = orient.to_stored(corner);
        DVec2::new(x.into(), y.into())
    };
    let origin = point([0.0, 0.0]);
    DAffine2 {
        matrix2: DMat2::from_cols(point([1.0, 0.0]) - origin, point([0.0, 1.0]) - origin),
        translation: origin,
    }
}

#[cfg(test)]
mod tests {
    use fm_core::{SourceKey, SurfaceKey, ThumbBucket};

    use super::*;
    use crate::FitMode;

    const WINDOW: Rect = Rect::new(0.0, 0.0, 1000.0, 800.0);

    fn picture(stage: SurfaceStage, orientation: Orientation) -> CanvasPicture {
        CanvasPicture {
            key: SurfaceKey {
                source: SourceKey([0; 16]),
                page: 0,
                stage,
            },
            orientation,
            full_size: Size::new(3000, 2000),
        }
    }

    fn place(zoom: f64, texture: Size, at_rest: bool, enlarge: Enlarge) -> Place {
        let picture = picture(SurfaceStage::Full, Orientation::Normal);
        let mut view = ViewTransform::fit(FitMode::Actual, picture.full_size, WINDOW);
        view.centre += 0.3;
        view.zoom = zoom;
        Place::new(&view, &picture, texture, at_rest, enlarge)
    }

    #[test]
    fn each_zoom_has_its_filter() {
        let full = Size::new(3000, 2000);
        let filter = |zoom, at_rest| place(zoom, full, at_rest, Enlarge::Auto).filter;
        let Filter::Mips(level) = filter(0.25, false) else {
            panic!("no mips at 25%")
        };
        assert!((level - 2.0).abs() < 1e-9);
        assert_eq!(filter(1.0, true), Filter::Exact);
        assert_eq!(filter(1.0, false), Filter::Exact);
        assert_eq!(filter(2.0, true), Filter::Enlarge(0.0));
        assert_eq!(filter(3.5, false), Filter::Enlarge(0.0));
        assert_eq!(filter(3.75, false), Filter::Enlarge(0.5));
        assert_eq!(filter(4.0, false), Filter::Enlarge(1.0));
        let grid = |zoom| place(zoom, full, true, Enlarge::Auto).grid;
        assert_eq!([7.5, 7.75, 8.0, 48.0].map(grid), [0.0, 0.5, 1.0, 1.0]);

        let sharp = place(1.5, full, false, Enlarge::Sharp).filter;
        assert_eq!(sharp, Filter::Enlarge(1.0));
        let smooth = place(48.0, full, false, Enlarge::Smooth).filter;
        assert_eq!(smooth, Filter::Enlarge(0.0));
    }

    #[test]
    fn a_fitted_texture_is_exact_at_rest_and_never_shows_its_texels() {
        // 1000 x 666.67 on screen.
        let fitted = Size::new(1000, 667);
        let zoom = 1.0 / 3.0;
        let rest = place(zoom, fitted, true, Enlarge::Auto);
        assert_eq!(rest.filter, Filter::Exact);
        assert_eq!(rest.bounds[0], rest.bounds[0].round());
        assert_ne!(
            place(zoom, fitted, false, Enlarge::Auto).filter,
            Filter::Exact
        );
        let near = place(16.0, fitted, true, Enlarge::Sharp);
        assert_eq!((near.filter, near.grid), (Filter::Enlarge(0.0), 0.0));
    }

    #[test]
    fn thumbnails_are_upright_already() {
        let texture = Size::new(384, 256);
        let picture = picture(
            SurfaceStage::Thumb(ThumbBucket::Px640),
            Orientation::Rotate90,
        );
        let mut view = ViewTransform::fit(FitMode::All, picture.full_size, WINDOW);
        view.orient = picture.orientation;
        let corner = |view: &ViewTransform| {
            let place = Place::new(view, &picture, texture, false, Enlarge::Auto);
            let shown = picture.shown_size(view.orient);
            let corner = view.image_to_screen(DVec2::ZERO, shown);
            place.texels.transform_point2(corner).round()
        };
        assert_eq!(corner(&view), DVec2::ZERO);
        // A quarter more puts the lower left corner there.
        view.turn(Orientation::Rotate90);
        assert_eq!(corner(&view), DVec2::new(0.0, 256.0));
    }

    #[test]
    fn a_picture_out_of_sight_is_not_drawn() {
        let mut place = place(0.1, Size::new(3000, 2000), true, Enlarge::Auto);
        assert!(place.visible(WINDOW, [1000, 800]).is_some());
        place.bounds = [DVec2::splat(-50.0), DVec2::splat(-1.0)];
        assert_eq!(place.visible(WINDOW, [1000, 800]), None);
    }
}
