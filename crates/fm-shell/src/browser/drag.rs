//! Files on their way out of the window or onto a folder.

use egui::{Response, Ui};
use fm_core::ItemId;

use super::BrowserState;
use crate::screen::{ScreenCx, ScreenOut};

#[derive(Default)]
pub(crate) struct State {}

/// `grid` is the whole grid. `begun` is the item under the pointer when a drag has just begun, which
/// takes the whole selection with it.
pub(super) fn show(
    _ui: &mut Ui,
    _cx: &ScreenCx<'_>,
    _browser: &mut BrowserState,
    _grid: &Response,
    _begun: Option<ItemId>,
    _out: &mut ScreenOut,
) {
}
