//! Batch 19.

use egui::Ui;

use crate::commands::Contexts;
use crate::screen::{ScreenCx, ScreenOut};
use crate::state::WindowState;

/// Its own, in `viewer.parts.compare`.
#[derive(Default)]
pub(crate) struct State {}

/// The context of its keys while it runs.
pub(super) fn contexts(_window: &WindowState) -> Contexts {
    Contexts::empty()
}

/// In each pass of egui, over the picture.
pub(super) fn show(_ui: &mut Ui, _cx: &ScreenCx<'_>, _out: &mut ScreenOut) {}
