//! The menu of a file, of several files and of the empty space.

use egui::Response;
use fm_core::{ItemId, SetSnapshot};

use super::BrowserState;
use crate::commands::{CommandDef, Contexts};
use crate::screen::{ScreenCx, ScreenOut};

pub(crate) const COMMANDS: &[CommandDef] = &[CommandDef::planned(
    "window.context_menu",
    Contexts::BROWSER,
)];

#[derive(Default)]
pub(crate) struct State {}

/// `grid` is the whole grid, for `Menu::context`. The right click has chosen the item under the
/// pointer before, or nothing beside the items.
pub(super) fn show(
    _cx: &ScreenCx<'_>,
    _browser: &mut BrowserState,
    _grid: &Response,
    _set: &SetSnapshot,
    _focus: Option<ItemId>,
    _out: &mut ScreenOut,
) {
}
