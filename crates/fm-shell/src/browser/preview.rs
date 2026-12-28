//! The pane at the right with the picture and its facts.

use egui::{Rect, Ui};
use fm_core::SetSnapshot;

use super::BrowserState;
use crate::screen::{ScreenCx, ScreenOut};

#[derive(Default)]
pub(crate) struct State {}

/// Beside the grid, in points. `window` is the width of the window.
pub(super) fn width(_browser: &BrowserState, _window: f32) -> f32 {
    0.0
}

pub(super) fn show(
    _ui: &mut Ui,
    _cx: &ScreenCx<'_>,
    _browser: &mut BrowserState,
    _area: Rect,
    _set: Option<&SetSnapshot>,
    _out: &mut ScreenOut,
) {
}
