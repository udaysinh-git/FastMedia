//! Zoom and pan of the picture on screen, as plain numbers. The canvas draws what stands here.

use fm_canvas::{DVec2, FitMode, MAX_ZOOM, MIN_ZOOM, ViewTransform, step_zoom};
use fm_core::{Orientation, Size, tune};
use fm_gpu::Rect;
use fm_motion::{Animated, Follow, Rest, Step, tokens};

/// Factor of a wheel notch and of a key press.
pub fn notch() -> f64 {
    1.0 + tune::ZOOM_STEP.get() / 100.0
}

/// How much of a movement may be left when it ends, as a part of the whole.
const REST: f64 = 1e-3;

/// Shared by the window, whose commands change it, and the image view, which draws with it.
#[derive(Clone, Debug)]
pub struct Camera {
    /// Carries over from picture to picture.
    fit: FitMode,
    /// The mode that a second press of the 100% toggle goes back to.
    last_fit: FitMode,
    /// Zoom and place stay when the picture changes.
    pub lock: bool,
    view: ViewTransform,
    /// Where `view` is going. Input counts from here, so quick notches add up.
    goal: ViewTransform,
    /// Where the movement began.
    from: ViewTransform,
    glide: Option<Glide>,
    /// Follows the fit mode when the window changes its size.
    fitted: bool,
    /// Upright and at full resolution. Empty without a picture.
    picture: Size,
    viewport: Rect,
    /// The view before the button was held down.
    held: Option<ViewTransform>,
}

#[derive(Clone, Copy, Debug)]
enum Glide {
    /// Wheel and keys.
    Zoom(Follow),
    /// Fit modes and the 100% toggle.
    Fit(Animated),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Side {
    Left,
    Right,
    Up,
    Down,
}

impl Side {
    pub fn parse(text: Option<&str>) -> Option<Self> {
        Some(match text? {
            "left" => Self::Left,
            "right" => Self::Right,
            "up" => Self::Up,
            "down" => Self::Down,
            _ => return None,
        })
    }

    /// The way of the window over the picture.
    fn direction(self) -> DVec2 {
        match self {
            Self::Left => DVec2::new(-1.0, 0.0),
            Self::Right => DVec2::new(1.0, 0.0),
            Self::Up => DVec2::new(0.0, -1.0),
            Self::Down => DVec2::new(0.0, 1.0),
        }
    }
}

impl Default for Camera {
    fn default() -> Self {
        let viewport = Rect::new(0.0, 0.0, 0.0, 0.0);
        let still = ViewTransform::fit(FitMode::default(), Size::default(), viewport);
        Self {
            fit: FitMode::default(),
            last_fit: FitMode::default(),
            lock: false,
            view: still,
            goal: still,
            from: still,
            glide: None,
            fitted: true,
            picture: Size::default(),
            viewport,
            held: None,
        }
    }
}

/// The view of a mode. A picture that is wider or higher than the window begins at its start.
pub fn fit_view(mode: FitMode, picture: Size, viewport: Rect) -> ViewTransform {
    let mut view = ViewTransform::fit(mode, picture, viewport);
    let height = f64::from(picture.height) * view.zoom;
    if mode == FitMode::Width && height > f64::from(viewport.height) {
        view.centre.y = f64::from(viewport.y) + height / 2.0;
    }
    let width = f64::from(picture.width) * view.zoom;
    if mode == FitMode::Height && width > f64::from(viewport.width) {
        view.centre.x = f64::from(viewport.x) + width / 2.0;
    }
    view
}

impl Camera {
    pub fn fit(&self) -> FitMode {
        self.fit
    }

    /// What this frame shows.
    pub fn view(&self) -> ViewTransform {
        self.view
    }

    /// Where the zoom is going, which the interface shows at once.
    pub fn zoom(&self) -> f64 {
        if self.held.is_some() {
            self.view.zoom
        } else {
            self.goal.zoom
        }
    }

    pub fn picture(&self) -> Size {
        self.picture
    }

    pub fn is_holding(&self) -> bool {
        self.held.is_some()
    }

    fn fit_view(&self) -> ViewTransform {
        ViewTransform {
            orient: self.goal.orient,
            ..fit_view(self.fit, self.picture, self.viewport)
        }
    }

    fn jump(&mut self, to: ViewTransform) {
        self.goal = to;
        self.view = to;
        self.glide = None;
    }

    /// Another picture, or the same one with a size that is known better. Never moves.
    pub fn show(&mut self, picture: Size, orient: Orientation, is_new: bool) {
        if !is_new && (picture, orient) == (self.picture, self.goal.orient) {
            return;
        }
        let before = (self.picture, self.goal);
        self.held = None;
        self.picture = picture;
        self.goal.orient = orient;
        if self.lock && !self.fitted && !before.0.is_empty() {
            // The same part of the next picture, to compare the two.
            let middle = self.middle();
            let place = before.1.screen_to_image(middle, before.0) / extent(before.0);
            let mut view = self.goal;
            view.centre = middle;
            view.centre =
                middle + (middle - view.image_to_screen(place * extent(picture), picture));
            view.clamp(picture, self.viewport);
            self.jump(view);
        } else {
            self.fitted = true;
            self.jump(self.fit_view());
        }
    }

    /// The area of the picture in physical pixels.
    pub fn set_viewport(&mut self, viewport: Rect) {
        if viewport == self.viewport {
            return;
        }
        let before = self.middle();
        self.viewport = viewport;
        self.held = None;
        if self.fitted {
            self.jump(self.fit_view());
        } else {
            let mut view = self.goal;
            view.centre += self.middle() - before;
            view.clamp(self.picture, viewport);
            self.jump(view);
        }
    }

    /// The mode of the settings, before the user has chosen one.
    pub fn start_with(&mut self, fit: FitMode) {
        self.fit = fit;
        self.last_fit = fit;
        if self.fitted {
            self.jump(self.fit_view());
        }
    }

    pub fn set_fit(&mut self, fit: FitMode) {
        self.fit = fit;
        if fit != FitMode::Actual {
            self.last_fit = fit;
        }
        self.fitted = true;
        self.go_to(self.fit_view(), Glide::Fit(Animated::new(0.0, tokens::FIT)));
    }

    /// Between 100% and the last fit mode.
    pub fn toggle_actual(&mut self) {
        let is_actual = self.fit == FitMode::Actual && self.fitted;
        self.set_fit(if is_actual {
            self.last_fit
        } else {
            FitMode::Actual
        });
    }

    /// One step in or out around a point of the window, or around its middle.
    pub fn zoom_step(&mut self, factor: f64, at: Option<[f32; 2]>) {
        let fit = self.fit.zoom(self.picture, self.viewport);
        let zoom = step_zoom(self.goal.zoom, factor, fit);
        let mut goal = self.goal;
        goal.zoom_at(at.map_or(self.middle(), point), zoom);
        goal.clamp(self.picture, self.viewport);
        self.fitted = goal == self.fit_view();
        self.go_to(goal, Glide::Zoom(Follow::new(0.0, tokens::ZOOM_TAU)));
    }

    /// Two fingers on a trackpad. They move smoothly by themselves.
    pub fn pinch(&mut self, factor: f64, at: [f32; 2]) {
        let fit = self.fit.zoom(self.picture, self.viewport);
        let zoom = self.goal.zoom * factor;
        let zoom = zoom.clamp(MIN_ZOOM.min(fit), MAX_ZOOM.max(fit));
        let mut goal = self.goal;
        goal.zoom_at(point(at), zoom);
        goal.clamp(self.picture, self.viewport);
        self.fitted = false;
        self.jump(goal);
    }

    fn go_to(&mut self, goal: ViewTransform, glide: Glide) {
        self.held = None;
        if goal == self.view {
            self.jump(goal);
            return;
        }
        self.from = self.view;
        if !tune::MOVE_ZOOM.is_on() {
            self.jump(goal);
            return;
        }
        self.goal = goal;
        self.glide = Some(match glide {
            Glide::Zoom(mut follow) => {
                follow.target = 1.0;
                Glide::Zoom(follow)
            }
            Glide::Fit(mut spring) => {
                spring.set_target(1.0);
                Glide::Fit(spring)
            }
        });
    }

    /// Whether the picture is wider and higher than the window.
    pub fn overflows(&self) -> [bool; 2] {
        // A fitted side can be a rounding error larger.
        let over = |side: u32, room: f32| f64::from(side) * self.goal.zoom > f64::from(room) + 0.5;
        [
            over(self.picture.width, self.viewport.width),
            over(self.picture.height, self.viewport.height),
        ]
    }

    pub fn can_pan(&self, side: Side) -> bool {
        let [wide, high] = self.overflows();
        match side {
            Side::Left | Side::Right => wide,
            Side::Up | Side::Down => high,
        }
    }

    /// Follows a drag.
    pub fn drag(&mut self, [x, y]: [f32; 2]) {
        let mut view = self.goal;
        view.centre += DVec2::new(x.into(), y.into());
        view.clamp(self.picture, self.viewport);
        self.fitted &= view == self.goal;
        self.jump(view);
    }

    /// Moves the window over the picture by `distance` physical pixels. Returns false when it is
    /// at the edge already.
    pub fn pan(&mut self, side: Side, distance: f32, smooth: bool) -> bool {
        let mut goal = self.goal;
        goal.centre -= side.direction() * f64::from(distance);
        goal.clamp(self.picture, self.viewport);
        if (goal.centre - self.goal.centre).length() < 0.5 {
            return false;
        }
        self.fitted = false;
        if smooth {
            self.go_to(goal, Glide::Zoom(Follow::new(0.0, tokens::ZOOM_TAU)));
        } else {
            self.jump(goal);
        }
        true
    }

    /// The size of the window along the way.
    pub fn page(&self, side: Side) -> f32 {
        match side {
            Side::Left | Side::Right => self.viewport.width,
            Side::Up | Side::Down => self.viewport.height,
        }
    }

    /// 100% under the pointer while the button is down. Returns false when the picture is not
    /// smaller than that, and the press stays an ordinary one.
    pub fn hold(&mut self, at: [f32; 2]) -> bool {
        let is_off = !tune::HOLD_TO_ZOOM.is_on();
        if is_off
            || self.picture.is_empty()
            || self.goal.zoom >= 1.0
            || self.overflows() != [false; 2]
        {
            return false;
        }
        self.held = Some(self.goal);
        self.hold_move(at);
        true
    }

    /// The point of the fitted picture under the pointer shows there, so all of the picture is
    /// within reach.
    pub fn hold_move(&mut self, at: [f32; 2]) {
        if let Some(mut view) = self.held {
            view.zoom_at(point(at), 1.0);
            self.view = view;
            self.glide = None;
        }
    }

    pub fn release(&mut self) -> bool {
        let held = self.held.take();
        if let Some(view) = held {
            self.jump(view);
        }
        held.is_some()
    }

    /// Turns or flips what is on screen.
    pub fn turn(&mut self, turn: Orientation) -> Orientation {
        self.held = None;
        let mut view = self.goal;
        view.turn(turn);
        self.picture = turn.apply(self.picture);
        self.goal = view;
        if self.fitted {
            view = self.fit_view();
        }
        view.clamp(self.picture, self.viewport);
        self.jump(view);
        view.orient
    }

    /// For the tools: shows a part of the picture, which is turned by `angle` around its middle. The
    /// part does not turn with it, and `middle` counts from that of the picture.
    pub fn show_part(&mut self, middle: [f64; 2], size: [f64; 2], angle: f64, margin: f32) {
        let room = |side: f32, part: f64| {
            let side = f64::from(side - 2.0 * margin).max(f64::from(side) / 4.0);
            side / part.max(1.0)
        };
        let zoom = room(self.viewport.width, size[0]).min(room(self.viewport.height, size[1]));
        let zoom = zoom.min(1.0);
        self.held = None;
        self.fitted = false;
        self.jump(ViewTransform {
            centre: self.middle() - DVec2::new(middle[0], middle[1]) * zoom,
            zoom,
            straighten: angle,
            ..self.goal
        });
    }

    /// Back to the fit mode after [`Self::show_part`].
    pub fn show_all(&mut self) {
        self.held = None;
        self.fitted = true;
        self.jump(self.fit_view());
    }

    /// The zoom shows more detail than a picture of the size of the window has.
    pub fn needs_full(&self) -> bool {
        let zoom = if self.held.is_some() {
            1.0
        } else {
            self.goal.zoom
        };
        let enough = FitMode::All.zoom(self.picture, self.viewport);
        !self.picture.is_empty() && enough < 1.0 && zoom > enough * 1.001
    }

    pub fn is_moving(&self) -> bool {
        self.glide.is_some()
    }

    /// Moves on by one frame. Returns true while it needs another.
    pub fn step(&mut self, step: Step) -> bool {
        let dt = step.movement();
        let (amount, moving) = match &mut self.glide {
            None => return false,
            Some(Glide::Zoom(follow)) => {
                let moving = follow.step(dt, REST);
                (follow.value, moving)
            }
            Some(Glide::Fit(spring)) => {
                let rest = Rest {
                    distance: REST as f32,
                    speed: 0.02,
                };
                let moving = spring.step(dt, rest);
                (f64::from(spring.value), moving)
            }
        };
        if moving {
            self.view = self.from.toward(&self.goal, amount);
        } else {
            self.jump(self.goal);
        }
        moving
    }

    fn middle(&self) -> DVec2 {
        let Rect {
            x,
            y,
            width,
            height,
        } = self.viewport;
        point([x + width / 2.0, y + height / 2.0])
    }
}

fn point([x, y]: [f32; 2]) -> DVec2 {
    DVec2::new(x.into(), y.into())
}

fn extent(size: Size) -> DVec2 {
    DVec2::new(size.width.into(), size.height.into())
}

#[cfg(test)]
mod tests {
    use fm_motion::MotionMode;

    use super::*;

    const WINDOW: Rect = Rect::new(0.0, 32.0, 1200.0, 768.0);
    const FRAME: Step = Step {
        dt: 1.0 / 60.0,
        mode: MotionMode::On,
    };

    fn camera(width: u32, height: u32) -> Camera {
        let mut camera = Camera::default();
        camera.set_viewport(WINDOW);
        camera.show(Size::new(width, height), Orientation::Normal, true);
        camera
    }

    fn settle(camera: &mut Camera) -> usize {
        (0..200).take_while(|_| camera.step(FRAME)).count()
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-6
    }

    #[test]
    fn a_large_picture_fits_and_a_small_one_keeps_its_size() {
        assert!(close(camera(6000, 4000).zoom(), 768.0 / 4000.0));
        assert!(close(camera(640, 480).zoom(), 1.0));
        assert!(!camera(640, 480).needs_full());
        assert!(!camera(6000, 4000).needs_full());
    }

    #[test]
    fn the_point_under_the_pointer_stays_during_a_zoom() {
        let mut camera = camera(6000, 4000);
        let pointer = [500.0, 300.0];
        let size = camera.picture();
        let start = camera.view().screen_to_image(point(pointer), size);
        for _ in 0..12 {
            camera.zoom_step(notch(), Some(pointer));
            for _ in 0..3 {
                let _ = camera.step(FRAME);
                let now = camera.view().screen_to_image(point(pointer), size);
                assert!((now - start).length() * camera.view().zoom < 1.0, "{now}");
            }
        }
        assert!(camera.needs_full());
        // 120 ms at 60 Hz, and the last part that nobody sees.
        assert!(settle(&mut camera) <= 18);
        assert!(!camera.is_moving());
    }

    #[test]
    fn the_wheel_stops_at_100_percent_and_at_the_fit() {
        let mut camera = camera(6000, 4000);
        let fit = camera.zoom();
        let zooms: Vec<f64> = (0..10)
            .map(|_| {
                camera.zoom_step(notch(), None);
                camera.zoom()
            })
            .collect();
        assert!(zooms.contains(&1.0), "{zooms:?}");
        let mut back = false;
        for _ in 0..12 {
            camera.zoom_step(1.0 / notch(), None);
            back |= close(camera.zoom(), fit);
        }
        assert!(back);
    }

    #[test]
    fn reduced_motion_arrives_in_one_frame() {
        let mut camera = camera(6000, 4000);
        camera.set_fit(FitMode::Actual);
        assert!(!camera.step(Step {
            mode: MotionMode::Reduced,
            ..FRAME
        }));
        assert_eq!(camera.view().zoom, 1.0);
    }

    #[test]
    fn a_drag_stops_at_the_edge_and_a_fitted_picture_does_not_move() {
        let mut fitted = camera(640, 480);
        let before = fitted.view();
        fitted.drag([50.0, 50.0]);
        assert_eq!(fitted.view(), before);

        let mut large = camera(2400, 1600);
        large.set_fit(FitMode::Actual);
        settle(&mut large);
        assert_eq!(large.overflows(), [true, true]);
        large.drag([1e6, -1e6]);
        assert_eq!(large.view().centre, DVec2::new(1200.0, 0.0));
        assert!(!large.pan(Side::Left, 100.0, false));
        assert!(large.pan(Side::Right, 100.0, false));
    }

    #[test]
    fn the_next_picture_fits_again_unless_the_zoom_is_locked() {
        let mut camera = camera(6000, 4000);
        let fit = camera.zoom();
        for _ in 0..12 {
            camera.zoom_step(notch(), Some([100.0, 100.0]));
        }
        settle(&mut camera);
        let zoom = camera.zoom();
        let looks_at = |camera: &Camera| {
            let place = camera
                .view()
                .screen_to_image(camera.middle(), camera.picture());
            place / extent(camera.picture())
        };
        let place = looks_at(&camera);
        camera.lock = true;
        camera.show(Size::new(3000, 4500), Orientation::Normal, true);
        assert_eq!(camera.zoom(), zoom);
        assert!((looks_at(&camera) - place).length() < 0.01);
        camera.lock = false;
        camera.show(Size::new(6000, 4000), Orientation::Normal, true);
        assert!(close(camera.zoom(), fit));
        assert!(!camera.is_moving());
    }

    #[test]
    fn holding_shows_100_percent_under_the_pointer_and_goes_back() {
        let mut camera = camera(6000, 4000);
        let before = camera.view();
        let at = [300.0, 200.0];
        let size = camera.picture();
        let seen = before.screen_to_image(point(at), size);
        assert!(camera.hold(at));
        assert_eq!(camera.view().zoom, 1.0);
        assert!((camera.view().screen_to_image(point(at), size) - seen).length() < 1e-6);
        assert!(camera.needs_full());
        assert!(camera.release());
        assert_eq!(camera.view(), before);
        camera.set_fit(FitMode::Actual);
        settle(&mut camera);
        assert!(!camera.hold(at));
    }

    #[test]
    fn a_resize_keeps_the_fit_and_a_turn_fits_again() {
        let mut camera = camera(6000, 4000);
        camera.set_viewport(Rect::new(0.0, 0.0, 600.0, 400.0));
        assert!(close(camera.zoom(), 0.1));
        assert_eq!(camera.turn(Orientation::Rotate90), Orientation::Rotate90);
        assert_eq!(camera.picture(), Size::new(4000, 6000));
        assert!(close(camera.zoom(), 400.0 / 6000.0));
    }

    #[test]
    fn a_tall_picture_begins_at_its_top_in_the_width_mode() {
        let mut camera = camera(600, 6000);
        camera.set_fit(FitMode::Width);
        settle(&mut camera);
        let top = camera.view().image_to_screen(DVec2::ZERO, camera.picture());
        assert_eq!(top, DVec2::new(0.0, 32.0));
        assert!(camera.pan(Side::Down, 100.0, true));
        settle(&mut camera);
        assert!(camera.pan(Side::Down, 1e9, false));
        assert!(!camera.pan(Side::Down, 100.0, false), "the bottom edge");
    }

    #[test]
    fn the_toggle_remembers_the_last_mode() {
        let mut camera = camera(6000, 4000);
        camera.set_fit(FitMode::Fill);
        camera.toggle_actual();
        assert_eq!((camera.fit(), camera.zoom()), (FitMode::Actual, 1.0));
        camera.toggle_actual();
        assert_eq!(camera.fit(), FitMode::Fill);
    }
}
