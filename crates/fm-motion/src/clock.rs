use std::time::{Duration, Instant};

use crate::tokens;

/// The refresh interval when the monitor does not tell one.
const USUAL_INTERVAL: Duration = Duration::from_nanos(16_666_667);
/// No animation has frames this far apart. The window slept and nobody told the clock.
const ASLEEP: Duration = Duration::from_millis(250);

/// The time of one frame. Every animation of a window steps by the same amount.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Step {
    /// Seconds of animation time, already multiplied by the speed setting. Zero while idle.
    /// Animations take [`Step::movement`] or [`Step::fade`], which also apply the mode.
    pub dt: f32,
    pub mode: MotionMode,
}

impl Step {
    /// Nothing moves.
    pub const fn idle() -> Self {
        Self {
            dt: 0.0,
            mode: MotionMode::On,
        }
    }

    /// Seconds for springs and zoom. Without movement it is infinite, which puts them at their
    /// target in one step.
    pub fn movement(self) -> f32 {
        match self.mode {
            MotionMode::On => self.dt,
            MotionMode::Reduced | MotionMode::Off => f32::INFINITY,
        }
    }

    /// Seconds for fades. Infinite when they are off as well.
    pub fn fade(self) -> f32 {
        match self.mode {
            MotionMode::On | MotionMode::Reduced => self.dt,
            MotionMode::Off => f32::INFINITY,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum MotionMode {
    #[default]
    On,
    /// A fade of 80 ms takes the place of movement. Dragging still follows the pointer.
    Reduced,
    /// Every change is immediate, fades too.
    Off,
}

impl MotionMode {
    /// The length of a fade in this mode, for one that takes `normal` otherwise.
    pub fn fade_length(self, normal: Duration) -> Duration {
        match self {
            Self::On => normal,
            Self::Reduced => normal.min(tokens::BLEND),
            Self::Off => Duration::ZERO,
        }
    }
}

/// Turns present times into steps. One per window, used on the interface thread only.
#[derive(Clone, Debug)]
pub struct MotionClock {
    last: Option<Instant>,
    interval: Duration,
    in_flight: bool,
    /// 0.5 to 2 from the settings, 0.1 through `--motion-speed`. Values outside 0.1 to 2 are cut.
    /// A gesture hands over its speed as it is: a slower clock shows the same path for longer.
    pub speed: f32,
    pub mode: MotionMode,
}

impl MotionClock {
    /// `interval` is the refresh interval of the monitor.
    pub fn new(interval: Duration) -> Self {
        Self {
            last: None,
            interval: usable(interval),
            in_flight: false,
            speed: 1.0,
            mode: MotionMode::On,
        }
    }

    /// Call it when the window moves to a monitor with another refresh rate.
    pub fn set_interval(&mut self, interval: Duration) {
        self.interval = usable(interval);
    }

    /// Call it once at the start of a frame. After idle and in the first frame of a flight the
    /// step is one refresh interval. During a flight a step is at most two intervals.
    pub fn begin(&mut self, predicted_present: Instant, in_flight: bool) -> Step {
        let last = self.last.replace(predicted_present);
        let gap = last.map(|last| predicted_present.saturating_duration_since(last));
        let flew = std::mem::replace(&mut self.in_flight, in_flight);
        let passed = match gap {
            None => self.interval,
            Some(gap) if in_flight && flew => gap.min(2 * self.interval),
            // Frames of a video or of the interface may be far apart, and the time since the last
            // of them is no part of a flight that starts now.
            Some(gap) if in_flight => gap.min(self.interval),
            Some(gap) if gap < ASLEEP => gap,
            Some(_) => self.interval,
        };
        let speed = if self.speed.is_nan() { 1.0 } else { self.speed };
        Step {
            dt: passed.as_secs_f32() * speed.clamp(0.1, 2.0),
            mode: self.mode,
        }
    }

    /// The window goes to sleep. The time until the next `begin` does not count. Also right after
    /// a frame of a playing video in which no animation moved.
    pub fn sleep(&mut self) {
        self.last = None;
        self.in_flight = false;
    }
}

fn usable(interval: Duration) -> Duration {
    if interval.is_zero() {
        USUAL_INTERVAL
    } else {
        interval
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Animated, Curve, Eased, Rest};

    const FRAME: Duration = Duration::from_millis(8);

    /// The first instant is only an origin. All others are added to it.
    fn clock() -> (MotionClock, Instant) {
        (MotionClock::new(FRAME), Instant::now())
    }

    fn millis(step: Step) -> f32 {
        (step.dt * 1000.0 * 1000.0).round() / 1000.0
    }

    #[test]
    fn a_step_is_the_time_between_two_frames() {
        let (mut clock, start) = clock();
        assert_eq!(millis(clock.begin(start, true)), 8.0);
        assert_eq!(millis(clock.begin(start + FRAME, true)), 8.0);
        assert_eq!(millis(clock.begin(start + FRAME * 3 / 2, true)), 4.0);
        assert_eq!(millis(clock.begin(start, true)), 0.0);
    }

    #[test]
    fn sleep_does_not_count() {
        let (mut clock, start) = clock();
        clock.begin(start, false);
        clock.sleep();
        let later = start + Duration::from_millis(40);
        assert_eq!(millis(clock.begin(later, false)), 8.0);
        let much_later = later + Duration::from_secs(30);
        assert_eq!(millis(clock.begin(much_later, false)), 8.0);
    }

    #[test]
    fn a_stall_is_cut_during_a_flight_only() {
        let (mut clock, start) = clock();
        clock.begin(start, true);
        let stalled = start + Duration::from_secs(1);
        assert_eq!(millis(clock.begin(stalled, true)), 16.0);
        clock.begin(stalled, false);
        let later = stalled + Duration::from_millis(100);
        assert_eq!(millis(clock.begin(later, false)), 100.0);
    }

    #[test]
    fn a_flight_does_not_start_with_the_time_since_a_video_frame() {
        let (mut clock, start) = clock();
        clock.begin(start, false);
        let start = start + Duration::from_millis(40);
        assert_eq!(millis(clock.begin(start, true)), 8.0);
        assert_eq!(millis(clock.begin(start + 2 * FRAME, true)), 16.0);
        clock.begin(start + 3 * FRAME, false);
        assert_eq!(millis(clock.begin(start + 6 * FRAME, true)), 8.0);
    }

    #[test]
    fn the_speed_scales_every_step() {
        let (mut clock, start) = clock();
        for (at, (speed, dt)) in (0..).zip([
            (0.5, 4.0),
            (2.0, 16.0),
            (0.1, 0.8),
            (0.0, 0.8),
            (50.0, 16.0),
            (f32::NAN, 8.0),
        ]) {
            clock.speed = speed;
            assert_eq!(millis(clock.begin(start + FRAME * at, true)), dt);
        }
    }

    #[test]
    fn an_unknown_refresh_rate_does_not_stop_the_time() {
        let start = Instant::now();
        let mut clock = MotionClock::new(Duration::ZERO);
        assert_eq!(millis(clock.begin(start, true)), 16.667);
        clock.set_interval(FRAME);
        clock.sleep();
        assert_eq!(millis(clock.begin(start, true)), 8.0);
    }

    #[test]
    fn the_mode_decides_what_still_moves() {
        let (mut clock, start) = clock();
        for (at, (mode, moves, fades, length)) in (0..).zip([
            (MotionMode::On, true, true, 120),
            (MotionMode::Reduced, false, true, 80),
            (MotionMode::Off, false, false, 0),
        ]) {
            clock.mode = mode;
            let step = clock.begin(start + FRAME * at, true);
            let mut value = Animated::new(0.0, tokens::OPEN);
            value.set_target(900.0);
            assert_eq!(value.step(step.movement(), Rest::PX), moves);
            assert_eq!(value.value == 900.0, !moves);
            let mut fade = Eased::new(0.0, 1.0, tokens::BLEND, Curve::Linear);
            assert_eq!(fade.step(step.fade()), fades);
            assert_eq!(fade.value() == 1.0, !fades);
            let length = Duration::from_millis(length);
            assert_eq!(mode.fade_length(tokens::CLOSE_FADE), length);
        }
        assert_eq!(Step::idle().movement(), 0.0);
    }
}
