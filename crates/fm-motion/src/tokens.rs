//! Every number of an animation by name, from 03 section 8. Nothing else in the program holds one.

use std::time::Duration;

use crate::Spring;

const fn spring(response: f32, damping: f32) -> Spring {
    Spring { response, damping }
}

// Springs reach 90% of the way after about 0.6 of the first number, and land a while later without
// a visible movement. Nothing should wait for the landing.
pub const OPEN: Spring = spring(0.28, 1.0);
pub const CLOSE: Spring = spring(0.24, 1.0);
/// After a drag, with the speed of the pointer. The only one that overshoots.
pub const RELEASE: Spring = spring(0.30, 0.85);
/// Change of the fit mode, and the 100% toggle.
pub const FIT: Spring = spring(0.18, 1.0);
pub const PANEL_IN: Spring = spring(0.18, 1.0);
pub const REFIT: Spring = spring(0.22, 1.0);
pub const COMPARE: Spring = spring(0.24, 1.0);
pub const CAMERA: Spring = spring(0.30, 1.0);
pub const REORDER: Spring = spring(0.18, 1.0);

/// From a thumbnail to a larger picture or the first video frame. Also every fade that stands in
/// for a movement with reduced motion.
pub const BLEND: Duration = Duration::from_millis(80);
pub const PANEL_OUT: Duration = Duration::from_millis(100);
pub const CLOSE_FADE: Duration = Duration::from_millis(120);
/// For [`Follow`](crate::Follow). A zoom step is 95% done after three times this, 120 ms.
pub const ZOOM_TAU: Duration = Duration::from_millis(40);
/// Next and previous are a cut, so that pictures can be compared.
pub const NEXT_ITEM: Duration = Duration::ZERO;
