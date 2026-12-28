//! A file large over the grid, and several files opened together.

use egui::Ui;
use fm_core::{ItemId, SetSnapshot};

use super::BrowserState;
use crate::commands::{CommandCx, Outcome};
use crate::screen::{ScreenCx, ScreenOut};

#[derive(Default)]
pub(crate) struct State {}

/// The command `browse.look`. After `Ignored` the key opens the file.
pub(crate) fn toggle(_cx: &mut CommandCx<'_>) -> Outcome {
    Outcome::Ignored
}

/// Opens all files of the selection with `OpenItems`. False when there are not several of them.
pub(crate) fn open_selection(_cx: &mut CommandCx<'_>) -> bool {
    false
}

pub(super) fn show(
    _ui: &mut Ui,
    _cx: &ScreenCx<'_>,
    _browser: &mut BrowserState,
    _set: Option<&SetSnapshot>,
    _focus: Option<ItemId>,
    _out: &mut ScreenOut,
) {
}

/// Esc.
pub(super) fn dismiss(_browser: &mut BrowserState) -> bool {
    false
}
