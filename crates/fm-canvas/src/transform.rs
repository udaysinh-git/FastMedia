use fm_core::{Orientation, Size};
use fm_gpu::Rect;
use glam::{DMat2, DVec2};

/// The range of zoom that the user can reach. Pictures whose fitted size is smaller go below it.
pub const MIN_ZOOM: f64 = 0.02;
pub const MAX_ZOOM: f64 = 64.0;

/// Where the picture lies in the window. `f64` keeps a pan exact on very large pictures.
///
/// Plain values without any motion of their own. An animation changes them before each frame,
/// for example with [`ViewTransform::toward`].
///
/// "Picture" is always the size of the upright picture at full resolution, after `orient`, see
/// `CanvasPicture::shown_size`. `viewport` and all points are in physical pixels of the window.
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
    /// Centres an upright picture in `viewport`. The caller sets `orient` when it is not normal.
    pub fn fit(mode: FitMode, picture: Size, viewport: Rect) -> Self {
        Self {
            centre: middle(viewport),
            zoom: mode.zoom(picture, viewport),
            orient: Orientation::Normal,
            straighten: 0.0,
        }
    }

    /// Changes the zoom and keeps the point of the picture under `cursor` where it is.
    pub fn zoom_at(&mut self, cursor: DVec2, zoom: f64) {
        self.centre = cursor + (self.centre - cursor) * (zoom / self.zoom);
        self.zoom = zoom;
    }

    /// Turns or flips what is on screen, around the centre of the picture.
    pub fn turn(&mut self, turn: Orientation) {
        let stored = |corner| self.orient.to_stored(turn.to_stored(corner));
        let corners = [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]];
        let same = |o: &Orientation| corners.iter().all(|&c| o.to_stored(c) == stored(c));
        let mut all = (1..=8).map(Orientation::from_exif);
        self.orient = all.find(same).unwrap_or(self.orient);
    }

    pub fn image_to_screen(&self, point: DVec2, picture: Size) -> DVec2 {
        self.centre + self.rotation() * (point - extent(picture) / 2.0) * self.zoom
    }

    pub fn screen_to_image(&self, point: DVec2, picture: Size) -> DVec2 {
        self.rotation().transpose() * (point - self.centre) / self.zoom + extent(picture) / 2.0
    }

    /// Stops the edge of the picture at the edge of the window, and centres an axis that fits.
    pub fn clamp(&mut self, picture: Size, viewport: Rect) {
        let turned = self.rotation();
        let size = extent(picture) * self.zoom;
        // The box around the turned picture.
        let size = (turned.x_axis * size.x).abs() + (turned.y_axis * size.y).abs();
        let middle = middle(viewport);
        let room = ((size - viewport_size(viewport)) / 2.0).max(DVec2::ZERO);
        self.centre = self.centre.max(middle - room).min(middle + room);
    }

    /// A view on the way to `end`, where `amount` runs from 0 to 1 and may overshoot.
    ///
    /// The zoom moves evenly in its logarithm. The centre follows so that the picture grows around
    /// one fixed point: after `end.zoom_at(cursor, zoom)` the point under the cursor stays there
    /// throughout, and an `end` that was clamped is still reached without a jump.
    pub fn toward(&self, end: &Self, amount: f64) -> Self {
        if amount == 1.0 {
            return *end;
        }
        let growth = (end.zoom / self.zoom).ln();
        let part = if growth.abs() < 1e-9 {
            amount
        } else {
            (growth * amount).exp_m1() / growth.exp_m1()
        };
        Self {
            centre: self.centre + (end.centre - self.centre) * part,
            zoom: self.zoom * (growth * amount).exp(),
            orient: end.orient,
            straighten: self.straighten + (end.straighten - self.straighten) * amount,
        }
    }

    /// The nearest view whose top left corner lies on a whole physical pixel. A turned picture has
    /// no such corner and stays as it is.
    pub fn on_whole_pixels(&self, picture: Size) -> Self {
        if self.straighten != 0.0 {
            return *self;
        }
        let half = extent(picture) * self.zoom / 2.0;
        Self {
            centre: round_corner(self.centre - half) + half,
            ..*self
        }
    }

    pub(crate) fn rotation(&self) -> DMat2 {
        DMat2::from_angle(self.straighten)
    }
}

/// The next zoom after a step such as 1.25 or 1 / 1.25. A step that would cross 100% or `fit`, the
/// zoom of the current fit mode, stops exactly on it.
pub fn step_zoom(zoom: f64, factor: f64, fit: f64) -> f64 {
    let target = (zoom * factor).clamp(MIN_ZOOM.min(fit), MAX_ZOOM.max(fit));
    // A zoom that comes out of an animation can be a hair away from the stop it rests on.
    let crossed = |stop: &f64| {
        let (from, to) = ((zoom / stop).ln(), (target / stop).ln());
        from.abs() > 1e-6 && from * to < 0.0
    };
    let mut stops = [1.0, fit];
    stops.sort_by(f64::total_cmp);
    if factor < 1.0 {
        stops.reverse();
    }
    stops.into_iter().find(crossed).unwrap_or(target)
}

/// Halves go to the left and up, as in [`Rect::fit`], so the first frame and the canvas agree.
pub(crate) fn round_corner(corner: DVec2) -> DVec2 {
    (corner - 0.5).ceil()
}

pub(crate) fn extent(size: Size) -> DVec2 {
    DVec2::new(size.width.into(), size.height.into())
}

fn viewport_size(viewport: Rect) -> DVec2 {
    DVec2::new(viewport.width.into(), viewport.height.into())
}

fn middle(viewport: Rect) -> DVec2 {
    DVec2::new(viewport.x.into(), viewport.y.into()) + viewport_size(viewport) / 2.0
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

impl FitMode {
    /// The zoom of an upright picture in this mode. 1 when either has no area.
    pub fn zoom(self, picture: Size, viewport: Rect) -> f64 {
        if picture.is_empty() || !(viewport.width > 0.0 && viewport.height > 0.0) {
            return 1.0;
        }
        let ratio = viewport_size(viewport) / extent(picture);
        match self {
            Self::Actual => 1.0,
            Self::Shrink => ratio.min_element().min(1.0),
            Self::All => ratio.min_element(),
            Self::Fill => ratio.max_element(),
            Self::Width => ratio.x,
            Self::Height => ratio.y,
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    const WINDOW: Rect = Rect::new(0.0, 40.0, 1200.0, 800.0);

    fn point(range: std::ops::Range<f64>) -> impl Strategy<Value = DVec2> {
        (range.clone(), range).prop_map(|(x, y)| DVec2::new(x, y))
    }

    prop_compose! {
        fn view()(
            centre in point(-5000.0..5000.0),
            zoom in 0.02f64..64.0,
            exif in 1u32..=8,
            straighten in prop_oneof![Just(0.0), -0.8f64..0.8],
        ) -> ViewTransform {
            ViewTransform { centre, zoom, orient: Orientation::from_exif(exif), straighten }
        }
    }

    fn picture() -> impl Strategy<Value = Size> {
        (1u32..200_000, 1u32..200_000).prop_map(|(width, height)| Size::new(width, height))
    }

    fn near(a: DVec2, b: DVec2) -> bool {
        (a - b).abs().max_element() < 1e-4
    }

    proptest! {
        #[test]
        fn the_point_under_the_cursor_stays_put(
            mut view in view(),
            picture in picture(),
            cursor in point(0.0..4000.0),
            zooms in prop::collection::vec(0.02f64..64.0, 1..40),
        ) {
            let before = view.screen_to_image(cursor, picture);
            for zoom in zooms {
                view.zoom_at(cursor, zoom);
                prop_assert!(near(view.image_to_screen(before, picture), cursor));
            }
        }

        #[test]
        fn it_stays_put_during_an_animation_too(
            view in view(),
            picture in picture(),
            cursor in point(0.0..4000.0),
            zoom in 0.02f64..64.0,
            amount in -0.1f64..1.1,
        ) {
            let start = ViewTransform { straighten: 0.0, ..view };
            let mut end = start;
            end.zoom_at(cursor, zoom);
            let between = start.toward(&end, amount);
            let point = start.screen_to_image(cursor, picture);
            prop_assert!(near(between.image_to_screen(point, picture), cursor));
            prop_assert_eq!(start.toward(&end, 0.0), start);
            prop_assert_eq!(start.toward(&end, 1.0), end);
        }

        #[test]
        fn points_go_there_and_back(view in view(), picture in picture(), p in point(0.0..1e5)) {
            let back = view.screen_to_image(view.image_to_screen(p, picture), picture);
            prop_assert!(near(back, p));
        }

        #[test]
        fn a_clamped_picture_leaves_no_gap(view in view(), picture in picture()) {
            let mut view = ViewTransform { straighten: 0.0, ..view };
            view.clamp(picture, WINDOW);
            let low = view.image_to_screen(DVec2::ZERO, picture);
            let high = view.image_to_screen(extent(picture), picture);
            let window = [DVec2::new(0.0, 40.0), DVec2::new(1200.0, 840.0)];
            for axis in 0..2 {
                let (low, high) = (low[axis], high[axis]);
                let (start, end) = (window[0][axis], window[1][axis]);
                if high - low <= end - start {
                    prop_assert!((low + high - start - end).abs() < 1e-6, "not centred");
                } else {
                    prop_assert!(low < start + 1e-6 && high > end - 1e-6, "a gap");
                }
            }
            let once = view;
            view.clamp(picture, WINDOW);
            prop_assert!(near(view.centre, once.centre));
        }

        #[test]
        fn whole_pixels_are_at_most_half_a_pixel_away(view in view(), picture in picture()) {
            let view = ViewTransform { straighten: 0.0, ..view };
            let rested = view.on_whole_pixels(picture);
            prop_assert!((rested.centre - view.centre).abs().max_element() < 0.5 + 1e-6);
            let corner = rested.image_to_screen(DVec2::ZERO, picture);
            prop_assert!(near(corner, corner.round()));
        }
    }

    #[test]
    fn fit_modes_give_the_zoom_of_the_spec() {
        let large = Size::new(2400, 800);
        let small = Size::new(300, 400);
        for (mode, for_large, for_small) in [
            (FitMode::Actual, 1.0, 1.0),
            (FitMode::Shrink, 0.5, 1.0),
            (FitMode::All, 0.5, 2.0),
            (FitMode::Fill, 1.0, 4.0),
            (FitMode::Width, 0.5, 4.0),
            (FitMode::Height, 1.0, 2.0),
        ] {
            assert_eq!(mode.zoom(large, WINDOW), for_large, "{mode:?}");
            assert_eq!(mode.zoom(small, WINDOW), for_small, "{mode:?}");
        }
        let view = ViewTransform::fit(FitMode::All, large, WINDOW);
        assert_eq!(view.centre, DVec2::new(600.0, 440.0));
        assert_eq!(FitMode::All.zoom(Size::default(), WINDOW), 1.0);
    }

    #[test]
    fn the_corner_agrees_with_the_first_frame() {
        for (width, height) in [(301, 401), (300, 400), (299, 200)] {
            let picture = Size::new(width, height);
            let view = ViewTransform::fit(FitMode::Shrink, picture, WINDOW);
            let corner = view
                .on_whole_pixels(picture)
                .image_to_screen(DVec2::ZERO, picture);
            let first = WINDOW.fit([width, height]);
            assert_eq!(corner, DVec2::new(first.x.into(), first.y.into()));
        }
    }

    #[test]
    fn steps_stop_on_100_percent_and_on_the_fit() {
        let fit = 0.45;
        for (zoom, factor, expected) in [
            (0.9, 1.25, 1.0),
            (1.0, 1.25, 1.25),
            (1.0 + 1e-12, 1.25, 1.25 + 1.25e-12),
            (1.1, 0.8, 1.0),
            (0.4, 1.25, 0.45),
            (0.5, 0.8, 0.45),
            // Both are crossed, the nearer one counts.
            (0.4, 4.0, 0.45),
            (2.0, 0.1, 1.0),
            (60.0, 1.25, 64.0),
            (0.021, 0.8, 0.02),
        ] {
            let found = step_zoom(zoom, factor, fit);
            assert!(
                (found - expected).abs() < 1e-9,
                "{zoom} * {factor}: {found}"
            );
        }
        // The fitted size of a very large picture stays in reach.
        assert_eq!(step_zoom(0.011, 0.8, 0.01), 0.01);
    }

    #[test]
    fn turns_add_up() {
        let mut view = ViewTransform::fit(FitMode::All, Size::new(3, 2), WINDOW);
        for expected in [
            Orientation::Rotate90,
            Orientation::Rotate180,
            Orientation::Rotate270,
            Orientation::Normal,
        ] {
            view.turn(Orientation::Rotate90);
            assert_eq!(view.orient, expected);
        }
        view.turn(Orientation::FlipH);
        view.turn(Orientation::Rotate90);
        // "A flip comes before the turn": mirrored, then a quarter clockwise.
        assert_eq!(view.orient.to_stored([0.0, 0.0]), [1.0, 1.0]);
        view.turn(Orientation::Rotate270);
        view.turn(Orientation::FlipH);
        assert_eq!(view.orient, Orientation::Normal);
    }
}
