//! Batch 9.

use egui::Ui;

use super::{SyncCx, Wake};
use crate::commands::Contexts;
use crate::screen::{ScreenCx, ScreenOut};
use crate::state::WindowState;

/// Its own, in `viewer.parts.slideshow`.
#[derive(Default)]
pub(crate) struct State {}

/// The context of its keys while it runs.
pub(super) fn contexts(_window: &WindowState) -> Contexts {
    Contexts::empty()
}

/// Once per frame. The clock is `cx.now`, and `wake` asks for a frame later.
pub(super) fn follow(_window: &mut WindowState, _cx: &SyncCx<'_>, _wake: &mut Wake) {}

/// In each pass of egui, over the picture.
pub(super) fn show(_ui: &mut Ui, _cx: &ScreenCx<'_>, _out: &mut ScreenOut) {}
