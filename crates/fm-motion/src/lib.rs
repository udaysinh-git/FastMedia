//! Springs, the motion clock and the animation tokens.
//!
//! No dependency, no thread and no clock of its own: the caller passes every time in.
//!
//! A frame takes one [`Step`] from the [`MotionClock`], gives [`Step::movement`] or
//! [`Step::fade`] to every value and asks for another frame while one of them returned true.
//! Join the results with `|` and not with `||`, which would leave the second value standing.
//! Nothing here waits: a new target, a `snap` or a gesture may come between any two steps.

mod animated;
mod clock;
mod spring;
pub mod tokens;

pub use animated::{Animated, AnimatedRect, Curve, Eased, Follow, Rest, progress};
pub use clock::{MotionClock, MotionMode, Step};
pub use spring::Spring;
