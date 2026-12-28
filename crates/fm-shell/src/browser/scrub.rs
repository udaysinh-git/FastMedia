//! The frames of a film under the pointer.

use egui::{Rect, Ui};
use fm_core::ItemId;

use super::BrowserState;
use crate::screen::{ScreenCx, ScreenOut};

#[derive(Default)]
pub(crate) struct State {}

/// The pointer is over this item, whose picture is at `frame`.
pub(super) fn show(
    _ui: &mut Ui,
    _cx: &ScreenCx<'_>,
    _browser: &mut BrowserState,
    _item: ItemId,
    _frame: Rect,
    _out: &mut ScreenOut,
) {
}
