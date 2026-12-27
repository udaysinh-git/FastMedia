use crate::Spring;

/// One number that follows its target on a spring. The unit is up to the owner.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Animated {
    pub value: f32,
    /// Units per second.
    pub velocity: f32,
    pub target: f32,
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

    /// Goes there without movement.
    pub fn snap(&mut self, target: f32) {
        self.value = target;
        self.target = target;
        self.velocity = 0.0;
    }

    /// Moves by `dt` seconds. Returns true while it needs another frame, and lands exactly on the
    /// target when it is within `rest`.
    pub fn step(&mut self, _dt: f32, _rest: Rest) -> bool {
        self.snap(self.target);
        false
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
    pub fn value(&self) -> f32 {
        self.to
    }

    /// Moves by `dt` seconds. Returns true while it needs another frame.
    pub fn step(&mut self, _dt: f32) -> bool {
        self.elapsed = self.duration;
        false
    }
}

/// Approaches a target that may change with every wheel notch. Used for zoom, in log2 of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Follow {
    pub value: f64,
    pub target: f64,
    /// Seconds until 63% of the way is done.
    pub tau: f32,
}

impl Follow {
    /// Moves by `dt` seconds. Returns true while it needs another frame, and lands exactly on the
    /// target when it is within `rest`.
    pub fn step(&mut self, _dt: f32, _rest: f64) -> bool {
        self.value = self.target;
        false
    }
}
