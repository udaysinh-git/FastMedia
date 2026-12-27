//! Springs, the motion clock and the animation tokens.
//!
//! No dependency, no thread and no clock of its own: the caller passes every time in. The stubs
//! place values at their target at once, so callers behave as with motion switched off.

mod animated;
mod clock;
mod spring;
pub mod tokens;

pub use animated::{Animated, Curve, Eased, Follow, Rest};
pub use clock::{MotionClock, MotionMode, Step};
pub use spring::Spring;
