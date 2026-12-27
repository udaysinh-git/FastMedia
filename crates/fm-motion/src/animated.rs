use std::time::Duration;

use crate::Spring;

/// One number that follows its target on a spring. The unit is up to the owner.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Animated {
    pub value: f32,
    /// Units per second.
    pub velocity: f32,
    pub target: f32,
    /// May change at any time. Place and speed carry on.
    pub spring: Spring,
}

impl Animated {
    /// At rest at `value`.
    pub fn new(value: f32, spring: Spring) -> Self {
        Self {
            value,
            velocity: 0.0,
            target: value,
            spring,
        }
    }

    /// Place and speed carry on, only the target changes.
    pub fn set_target(&mut self, target: f32) {
        self.target = target;
    }

    /// Hands over the speed of a gesture, in units per second.
    pub fn set_velocity(&mut self, velocity: f32) {
        self.velocity = finite(velocity);
    }

    /// Goes there without movement.
    pub fn snap(&mut self, target: f32) {
        self.value = target;
        self.target = target;
        self.velocity = 0.0;
    }

    /// Moves by `dt` seconds, usually [`Step::movement`](crate::Step::movement). Returns true
    /// while it needs another frame, and lands exactly on the target when it is within `rest`.
    #[must_use]
    pub fn step(&mut self, dt: f32, rest: Rest) -> bool {
        let moving = advance(
            &mut self.value,
            &mut self.velocity,
            self.target,
            self.spring,
            dt,
            rest,
        );
        if !moving {
            self.snap(self.target);
        }
        moving
    }

    /// Whether the next step can change the value.
    pub fn is_moving(&self) -> bool {
        differs(self.value, self.target) || differs(self.velocity, 0.0)
    }
}

/// A rectangle as `[x, y, width, height]`, on one spring. For the place of a picture in physical
/// pixels as well as for its crop, which needs a finer [`Rest`].
///
/// The four numbers obey the same linear equation, so every edge and the centre move as if they
/// had a spring of their own, and between two rectangles of the same shape the shape stays.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AnimatedRect {
    pub value: [f32; 4],
    /// Units per second.
    pub velocity: [f32; 4],
    pub target: [f32; 4],
    /// May change at any time. Place and speed carry on.
    pub spring: Spring,
}

impl AnimatedRect {
    /// At rest at `value`.
    pub fn new(value: [f32; 4], spring: Spring) -> Self {
        Self {
            value,
            velocity: [0.0; 4],
            target: value,
            spring,
        }
    }

    /// Place and speed carry on, only the target changes. Cheap enough for every frame.
    pub fn set_target(&mut self, target: [f32; 4]) {
        self.target = target;
    }

    /// Hands over the speed of a drag that moves the whole rectangle.
    pub fn set_velocity(&mut self, [x, y]: [f32; 2]) {
        self.velocity = [finite(x), finite(y), 0.0, 0.0];
    }

    /// Goes there without movement. A drag calls it for every new pointer position.
    pub fn snap(&mut self, target: [f32; 4]) {
        self.value = target;
        self.target = target;
        self.velocity = [0.0; 4];
    }

    /// Like [`Animated::step`]. All sides land in the same frame.
    #[must_use]
    pub fn step(&mut self, dt: f32, rest: Rest) -> bool {
        let mut moving = false;
        let sides = self.value.iter_mut().zip(&mut self.velocity);
        for ((value, velocity), &target) in sides.zip(&self.target) {
            moving |= advance(value, velocity, target, self.spring, dt, rest);
        }
        if !moving {
            self.snap(self.target);
        }
        moving
    }

    /// Whether the next step can change the value.
    pub fn is_moving(&self) -> bool {
        let mut sides = self.value.iter().zip(&self.target);
        sides.any(|(value, target)| differs(*value, *target))
            || self.velocity.iter().any(|speed| differs(*speed, 0.0))
    }

    /// The value for drawing. A fast throw into a tiny target may swing past a width of zero.
    pub fn rect(&self) -> [f32; 4] {
        let [x, y, width, height] = self.value;
        [x, y, width.max(0.0), height.max(0.0)]
    }
}

/// Returns true while it is further away or faster than `rest`. The caller lands it otherwise.
fn advance(
    value: &mut f32,
    velocity: &mut f32,
    target: f32,
    spring: Spring,
    dt: f32,
    rest: Rest,
) -> bool {
    let (x, v) = spring.step(*value - target, *velocity, dt);
    *value = target + x;
    *velocity = v;
    // Both are false for a value that is not a number, so a bad input cannot keep a window awake.
    x.abs() > rest.distance || v.abs() > rest.speed
}

fn differs(a: f32, b: f32) -> bool {
    (a - b).abs() > 0.0
}

fn finite(velocity: f32) -> f32 {
    if velocity.is_finite() { velocity } else { 0.0 }
}

/// How far `value` is on its way, from 0 to 1. For what follows a movement and has no timing of
/// its own, such as the scrim, a corner radius or a late blend. An overshoot stays at 1.
pub fn progress(value: f32, from: f32, to: f32) -> f32 {
    let covered = (value - from) / (to - from);
    if covered.is_finite() {
        covered.clamp(0.0, 1.0)
    } else {
        1.0
    }
}

/// When a movement counts as finished: both limits have to be met.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rest {
    pub distance: f32,
    /// Units per second.
    pub speed: f32,
}

impl Rest {
    /// For values in physical pixels.
    pub const PX: Self = Self {
        distance: 0.25,
        speed: 5.0,
    };

    /// For opacity and other values from 0 to 1: half a step of an 8 bit channel.
    pub const UNIT: Self = Self {
        distance: 0.002,
        speed: 0.04,
    };
}

/// A change of fixed length, for fades.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Eased {
    pub from: f32,
    pub to: f32,
    /// Seconds since the start.
    pub elapsed: f32,
    /// Seconds.
    pub duration: f32,
    pub curve: Curve,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Curve {
    #[default]
    Linear,
    /// Fast at the start, slow at the end.
    EaseOut,
}

impl Eased {
    pub fn new(from: f32, to: f32, duration: Duration, curve: Curve) -> Self {
        Self {
            from,
            to,
            elapsed: 0.0,
            duration: duration.as_secs_f32(),
            curve,
        }
    }

    pub fn value(&self) -> f32 {
        if !self.is_moving() {
            return self.to;
        }
        let t = self.elapsed / self.duration;
        let covered = match self.curve {
            Curve::Linear => t,
            Curve::EaseOut => 1.0 - (1.0 - t).powi(3),
        };
        self.from + (self.to - self.from) * covered
    }

    /// Starts again from the present value, so a fade can turn round halfway without a jump.
    pub fn retarget(&mut self, to: f32, duration: Duration) {
        *self = Self::new(self.value(), to, duration, self.curve);
    }

    /// Moves by `dt` seconds, usually [`Step::fade`](crate::Step::fade). Returns true while it
    /// needs another frame.
    #[must_use]
    pub fn step(&mut self, dt: f32) -> bool {
        self.elapsed = (self.elapsed + dt).min(self.duration);
        self.is_moving()
    }

    pub fn is_moving(&self) -> bool {
        self.elapsed < self.duration
    }
}

/// Approaches a target that may change with every wheel notch. Used for zoom, in log2 of it.
///
/// It is fastest in its first frame, where a spring has to gain speed first, so a wheel notch
/// shows at once. The price is a jump in speed at a new target.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Follow {
    pub value: f64,
    pub target: f64,
    /// Seconds until 63% of the way is done. 95% takes three times as long.
    pub tau: f32,
}

impl Follow {
    /// At rest at `value`.
    pub fn new(value: f64, tau: Duration) -> Self {
        Self {
            value,
            target: value,
            tau: tau.as_secs_f32(),
        }
    }

    /// Goes there without movement.
    pub fn snap(&mut self, target: f64) {
        self.value = target;
        self.target = target;
    }

    /// Moves by `dt` seconds, usually [`Step::movement`](crate::Step::movement). Returns true
    /// while it needs another frame, and lands exactly on the target when it is within `rest`.
    #[must_use]
    pub fn step(&mut self, dt: f32, rest: f64) -> bool {
        let left = (self.value - self.target) * f64::from(-dt / self.tau).exp();
        let moving = left.abs() > rest;
        self.value = if moving {
            self.target + left
        } else {
            self.target
        };
        moving
    }

    pub fn is_moving(&self) -> bool {
        (self.value - self.target).abs() > 0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokens;

    const RATES: [u32; 3] = [60, 120, 240];
    const CELL: [f32; 4] = [212.0, 640.0, 180.0, 120.0];
    const CANVAS: [f32; 4] = [0.0, 40.0, 1620.0, 1080.0];

    fn close(a: f32, b: f32, tolerance: f32) {
        assert!((a - b).abs() <= tolerance, "{a} is not close to {b}");
    }

    fn open(from: [f32; 4], to: [f32; 4]) -> AnimatedRect {
        let mut rect = AnimatedRect::new(from, tokens::OPEN);
        rect.set_target(to);
        rect
    }

    /// Runs a tenth of a second at the rate, which is still in the middle of the movement.
    fn run(rate: u32, mut step: impl FnMut(f32)) {
        for _ in 0..rate / 10 {
            step(1.0 / rate as f32);
        }
    }

    #[test]
    fn every_rate_gives_the_same_value() {
        for spring in [tokens::OPEN, tokens::RELEASE] {
            let ends = RATES.map(|rate| {
                let mut value = Animated::new(0.0, spring);
                value.set_target(1000.0);
                value.set_velocity(-2000.0);
                run(rate, |dt| assert!(value.step(dt, Rest::PX)));
                value.set_target(300.0);
                run(rate, |dt| assert!(value.step(dt, Rest::PX)));
                value
            });
            for end in ends {
                close(end.value, ends[0].value, 0.01);
                close(end.velocity, ends[0].velocity, 0.2);
            }
        }
        let zooms = RATES.map(|rate| {
            let mut zoom = Follow::new(0.0, tokens::ZOOM_TAU);
            zoom.target = 1.0;
            run(rate, |dt| assert!(zoom.step(dt, 1e-4)));
            zoom.value as f32
        });
        let fades = RATES.map(|rate| {
            let mut fade = Eased::new(0.0, 1.0, tokens::CLOSE_FADE, Curve::EaseOut);
            run(rate, |dt| assert!(fade.step(dt)));
            fade.value()
        });
        for (zoom, fade) in zooms.into_iter().zip(fades) {
            close(zoom, 1.0 - (-2.5f32).exp(), 1e-5);
            close(fade, 1.0 - (1.0f32 / 6.0).powi(3), 1e-5);
        }
    }

    #[test]
    fn uneven_frames_give_the_same_value() {
        let mut even = open(CELL, CANVAS);
        let mut uneven = even;
        assert!(even.step(0.1, Rest::PX));
        for dt in [0.004, 0.031, 0.0, 0.002, 0.05, 0.013] {
            assert!(uneven.step(dt, Rest::PX));
        }
        for (a, b) in even.value.into_iter().zip(uneven.value) {
            close(a, b, 0.01);
        }
    }

    /// Measured from positions, since a jump in the field alone would not be seen.
    #[test]
    fn speed_is_continuous_after_a_new_target() {
        const SHORT: f32 = 1e-4;
        let mut value = Animated::new(0.0, tokens::OPEN);
        value.set_target(1000.0);
        assert!(value.step(0.044, Rest::PX));
        let before = value.value;
        assert!(value.step(SHORT, Rest::PX));
        let turn = value.value;
        value.set_target(0.0);
        value.spring = tokens::CLOSE;
        assert_eq!(value.value, turn);
        assert!(value.step(SHORT, Rest::PX));
        let (into, out) = ((turn - before) / SHORT, (value.value - turn) / SHORT);
        assert!(into > 8000.0, "{into} px/s");
        close(into, out, 100.0);
    }

    #[test]
    fn a_reversed_flight_goes_on_and_then_returns() {
        let mut flight = open(CELL, CANVAS);
        for _ in 0..5 {
            assert!(flight.step(1.0 / 120.0, Rest::PX));
        }
        let turn = flight.value[2];
        flight.set_target(CELL);
        flight.spring = tokens::CLOSE;
        assert!(flight.step(1.0 / 120.0, Rest::PX));
        assert!(flight.value[2] > turn);
        let mut frames = 1;
        while flight.step(1.0 / 120.0, Rest::PX) {
            frames += 1;
            assert!(frames < 120, "it does not come to rest");
        }
        assert_eq!(flight, AnimatedRect::new(CELL, tokens::CLOSE));
    }

    #[test]
    fn the_shape_of_the_picture_stays() {
        let mut flight = open(CELL, CANVAS);
        while flight.step(1.0 / 144.0, Rest::PX) {
            let [_, _, width, height] = flight.rect();
            close(width / height, 1.5, 1e-4);
        }
        assert_eq!(flight.rect(), CANVAS);
    }

    /// A drag moves the rectangle by hand, and the release goes on at the speed of the pointer.
    #[test]
    fn a_release_starts_at_the_speed_of_the_drag() {
        let mut flight = AnimatedRect::new(CANVAS, tokens::OPEN);
        let dragged = [30.0, 200.0, 1296.0, 864.0];
        flight.snap(dragged);
        assert!(!flight.is_moving());
        flight.set_target(CELL);
        flight.spring = tokens::RELEASE;
        flight.set_velocity([400.0, 2400.0]);
        assert!(flight.is_moving());
        assert!(flight.step(1e-4, Rest::PX));
        close((flight.value[0] - dragged[0]) / 1e-4, 400.0, 20.0);
        close((flight.value[1] - dragged[1]) / 1e-4, 2400.0, 20.0);
        while flight.step(1.0 / 60.0, Rest::PX) {}
        assert_eq!(flight.value, CELL);
    }

    #[test]
    fn it_moves_until_it_rests_on_the_target() {
        let mut value = Animated::new(10.0, tokens::FIT);
        assert!(!value.is_moving());
        assert!(!value.step(0.008, Rest::PX));
        value.set_target(500.0);
        assert!(value.is_moving());
        let mut seconds = 0.0;
        while value.step(1.0 / 240.0, Rest::PX) {
            assert!(value.is_moving());
            seconds += 1.0 / 240.0;
            assert!(seconds < 0.4, "it does not come to rest");
        }
        assert!(!value.is_moving());
        assert_eq!(value, Animated::new(500.0, tokens::FIT));
    }

    /// At the turning point or on the way through the target, one of the two limits is met.
    #[test]
    fn passing_the_target_is_no_rest() {
        let mut value = Animated::new(100.0, tokens::RELEASE);
        value.set_velocity(3000.0);
        assert!(value.step(0.0, Rest::PX));
        value.set_velocity(0.0);
        value.set_target(130.0);
        assert!(value.step(0.0, Rest::PX));
    }

    #[test]
    fn all_sides_land_together() {
        let mut rect = open([0.0, 0.0, 100.0, 100.0], [0.0, 0.1, 100.0, 900.0]);
        assert!(rect.step(0.001, Rest::PX));
        assert!(rect.value[1] < 0.1);
        while rect.step(0.004, Rest::PX) {}
        assert_eq!(rect.value, rect.target);
    }

    #[test]
    fn a_bad_number_does_not_keep_the_window_awake() {
        let mut value = Animated::new(0.0, tokens::OPEN);
        value.set_velocity(f32::NAN);
        assert!(!value.is_moving());
        value.velocity = f32::INFINITY;
        while value.step(0.008, Rest::PX) {}
        assert_eq!(value.value, 0.0);
        value.set_target(f32::NAN);
        assert!(!value.step(0.008, Rest::PX));
        assert!(!value.is_moving());
        value.snap(3.0);
        assert_eq!(value.value, 3.0);
    }

    #[test]
    fn a_thrown_rectangle_has_no_negative_size() {
        let mut rect = AnimatedRect::new([5.0, 5.0, 10.0, 10.0], tokens::RELEASE);
        rect.velocity[2] = -5000.0;
        assert!(rect.step(0.01, Rest::PX));
        assert!(rect.value[2] < 0.0);
        assert_eq!(rect.rect()[2], 0.0);
    }

    #[test]
    fn progress_stays_between_its_ends() {
        assert_eq!(progress(180.0, 180.0, 1620.0), 0.0);
        assert_eq!(progress(900.0, 180.0, 1620.0), 0.5);
        assert_eq!(progress(900.0, 1620.0, 180.0), 0.5);
        assert_eq!(progress(1700.0, 180.0, 1620.0), 1.0);
        assert_eq!(progress(100.0, 180.0, 1620.0), 0.0);
        assert_eq!(progress(5.0, 5.0, 5.0), 1.0);
    }

    #[test]
    fn a_fade_turns_round_without_a_jump() {
        let mut fade = Eased::new(0.0, 1.0, tokens::BLEND, Curve::Linear);
        assert_eq!(fade.value(), 0.0);
        assert!(fade.step(0.02));
        close(fade.value(), 0.25, 1e-6);
        let shown = fade.value();
        fade.retarget(0.0, tokens::BLEND);
        assert_eq!(fade.value(), shown);
        assert!(fade.step(0.04));
        close(fade.value(), 0.125, 1e-6);
        assert!(!fade.step(0.05));
        assert_eq!(fade.value(), 0.0);
        assert_eq!(
            Eased::new(0.2, 1.0, Duration::ZERO, Curve::EaseOut).value(),
            1.0
        );
    }

    /// The shares named in research 07 section 9.
    #[test]
    fn a_zoom_step_shows_at_once_and_collects_notches() {
        let mut zoom = Follow::new(2.0, tokens::ZOOM_TAU);
        assert!(!zoom.is_moving());
        zoom.target += 1.0;
        assert!(zoom.step(1.0 / 120.0, 1e-3));
        close(zoom.value as f32, 2.19, 0.005);
        assert!(zoom.step(0.12 - 1.0 / 120.0, 1e-3));
        close(zoom.value as f32, 2.95, 0.005);
        zoom.target += 1.0;
        while zoom.step(1.0 / 120.0, 1e-3) {
            assert!(zoom.value < 4.0);
        }
        assert_eq!(zoom.value, 4.0);
        assert!(!zoom.is_moving());
    }
}
