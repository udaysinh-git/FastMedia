//! Asks before files are deleted for good.

use crate::screen::{ScreenCx, ScreenOut};

#[derive(Default)]
pub(super) struct State {}

pub(super) fn show(_ui: &mut egui::Ui, _cx: &ScreenCx<'_>, _out: &mut ScreenOut) {}
