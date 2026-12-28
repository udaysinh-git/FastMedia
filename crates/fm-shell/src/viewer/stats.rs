//! What the player does. Batch 12.

use egui::Ui;

use crate::screen::{ScreenCx, ScreenOut};

/// Its own, in `viewer.parts.stats`.
#[derive(Default)]
pub(crate) struct State {}

/// In each pass of egui, over the picture.
pub(super) fn show(_ui: &mut Ui, _cx: &ScreenCx<'_>, _out: &mut ScreenOut) {}
