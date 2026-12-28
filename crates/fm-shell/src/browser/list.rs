//! The folder as rows with columns.

use egui::{Rect, Ui};
use fm_core::{ItemId, SetSnapshot};

use super::BrowserState;
use crate::screen::{ScreenCx, ScreenOut};

#[derive(Default)]
pub(crate) struct State {}

/// Returns false when the folder is shown as a grid.
pub(super) fn show(
    _ui: &mut Ui,
    _cx: &ScreenCx<'_>,
    _browser: &mut BrowserState,
    _area: Rect,
    _set: &SetSnapshot,
    _focus: &mut Option<ItemId>,
    _out: &mut ScreenOut,
) -> bool {
    false
}
