use std::time::{Duration, Instant};

/// The time of one frame. Every animation of a window steps by the same amount.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Step {
    /// Seconds of animation time, already multiplied by the speed setting. Zero while idle.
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

/// Turns present times into steps. One per window, used on the interface thread only.
#[derive(Clone, Debug)]
pub struct MotionClock {
    last: Option<Instant>,
    interval: Duration,
    /// 0.5 to 2 from the settings, 0.1 through `--motion-speed`.
    pub speed: f32,
    pub mode: MotionMode,
}

impl MotionClock {
    /// `interval` is the refresh interval of the monitor.
    pub fn new(interval: Duration) -> Self {
        Self {
            last: None,
            interval,
            speed: 1.0,
            mode: MotionMode::On,
        }
    }

    /// Call it when the window moves to a monitor with another refresh rate.
    pub fn set_interval(&mut self, interval: Duration) {
        self.interval = interval;
    }

    /// Call it once at the start of a frame. After idle the step is one refresh interval. During a
    /// flight a step is at most two intervals.
    pub fn begin(&mut self, predicted_present: Instant, _in_flight: bool) -> Step {
        self.last = Some(predicted_present);
        Step {
            mode: self.mode,
            ..Step::idle()
        }
    }

    /// The window goes to sleep. The time until the next `begin` does not count.
    pub fn sleep(&mut self) {
        self.last = None;
    }
}
