//! Every number of an animation by name, from 03 section 8. Nothing else in the program holds one.

use std::time::Duration;

use crate::Spring;

const fn spring(response: f32, damping: f32) -> Spring {
    Spring { response, damping }
}

pub const OPEN: Spring = spring(0.28, 1.0);
pub const CLOSE: Spring = spring(0.24, 1.0);
pub const RELEASE: Spring = spring(0.30, 0.85);
pub const FIT: Spring = spring(0.18, 1.0);
pub const PANEL_IN: Spring = spring(0.18, 1.0);
pub const REFIT: Spring = spring(0.22, 1.0);
pub const COMPARE: Spring = spring(0.24, 1.0);
pub const CAMERA: Spring = spring(0.30, 1.0);
pub const REORDER: Spring = spring(0.18, 1.0);

pub const BLEND: Duration = Duration::from_millis(80);
pub const PANEL_OUT: Duration = Duration::from_millis(100);
pub const CLOSE_FADE: Duration = Duration::from_millis(120);
pub const ZOOM_TAU: Duration = Duration::from_millis(40);
