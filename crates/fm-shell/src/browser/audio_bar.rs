//! Music that goes on while the user looks at folders.

use egui::{Rect, Ui};

use super::BrowserState;
use crate::screen::{ScreenCx, ScreenOut};

#[derive(Default)]
pub(crate) struct State {}

/// Above the status bar, in points.
pub(super) fn height(_browser: &BrowserState) -> f32 {
    0.0
}

pub(super) fn show(
    _ui: &mut Ui,
    _cx: &ScreenCx<'_>,
    _browser: &mut BrowserState,
    _area: Rect,
    _out: &mut ScreenOut,
) {
}
