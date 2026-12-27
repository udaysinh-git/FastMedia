/// A damped spring with an exact solution, so the result does not depend on the number of steps.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spring {
    /// Seconds of one swing without damping.
    pub response: f32,
    /// 1 is critical damping, which never overshoots.
    pub damping: f32,
}

impl Spring {
    /// `x` is value minus target, `v` its change per second, `dt` in seconds. Returns both after
    /// the step.
    pub fn step(self, _x: f32, _v: f32, _dt: f32) -> (f32, f32) {
        (0.0, 0.0)
    }
}
