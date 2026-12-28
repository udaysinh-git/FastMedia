//! The field that narrows the folder, the choice of kinds, and the bar about subfolders.

use egui::{Rect, Ui};
use fm_core::SetSnapshot;

use super::BrowserState;
use crate::commands::{CommandDef, Contexts};
use crate::screen::{ScreenCx, ScreenOut};

pub(crate) const COMMANDS: &[CommandDef] = &[
    CommandDef::planned("browse.filter", Contexts::BROWSER),
    CommandDef::planned("browse.filter_kind", Contexts::BROWSER),
    CommandDef::planned("browse.subfolders", Contexts::BROWSER),
];

#[derive(Default)]
pub(crate) struct State {}

/// Between the header and the grid, in points. 0 when it is closed.
pub(super) fn height(_browser: &BrowserState) -> f32 {
    0.0
}

/// Change `browser.view`, and the next frame shows it.
pub(super) fn show(
    _ui: &mut Ui,
    _cx: &ScreenCx<'_>,
    _browser: &mut BrowserState,
    _area: Rect,
    _set: Option<&SetSnapshot>,
    _out: &mut ScreenOut,
) {
}

/// `38 of 2,014` in place of the count in the status bar.
pub(super) fn count(_browser: &BrowserState, _set: &SetSnapshot) -> Option<String> {
    None
}

/// Esc.
pub(super) fn dismiss(_browser: &mut BrowserState) -> bool {
    false
}
