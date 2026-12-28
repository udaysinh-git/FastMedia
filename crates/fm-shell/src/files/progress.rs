//! How far an operation is, in the status bar.

use egui::{Rect, Ui};
use fm_engine::{FileProgress, OpId};

use crate::screen::{ScreenCx, ScreenOut};
use crate::state::WindowState;

#[derive(Default)]
pub(super) struct State {}

pub(super) fn changed(_window: &mut WindowState, _op: OpId, _progress: &FileProgress) {}

pub(super) fn ended(_window: &mut WindowState, _op: OpId) {}

/// Draws at the right end of `area`, which is free, and returns what is left of it.
pub(crate) fn show(_ui: &mut Ui, _cx: &ScreenCx<'_>, area: Rect, _out: &mut ScreenOut) -> Rect {
    area
}
