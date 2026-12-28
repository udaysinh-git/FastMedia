//! The button for the intro and the card of the next episode. Batch 12.

use egui::Ui;

use super::{SyncCx, Wake};
use crate::screen::{ScreenCx, ScreenOut};
use crate::state::WindowState;

/// Its own, in `viewer.parts.episodes`.
#[derive(Default)]
pub(crate) struct State {}

/// Once per frame.
pub(super) fn follow(_window: &mut WindowState, _cx: &SyncCx<'_>, _wake: &mut Wake) {}

/// In each pass of egui, over the picture.
pub(super) fn show(_ui: &mut Ui, _cx: &ScreenCx<'_>, _out: &mut ScreenOut) {}
