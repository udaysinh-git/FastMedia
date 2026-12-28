//! New files that wait, because the grid would jump under the user.

use egui::{Rect, Ui};
use fm_engine::{Engine, Event};

use super::BrowserState;
use crate::commands::{CommandDef, Contexts};
use crate::screen::{ScreenCx, ScreenOut};
use crate::state::WindowState;

pub(crate) const COMMANDS: &[CommandDef] =
    &[CommandDef::planned("browse.accept_new", Contexts::BROWSER)];

#[derive(Default)]
pub(crate) struct State {}

/// In each frame: tells the engine with `HoldAdditions` whether new files have to wait.
pub(super) fn sync(_window: &mut WindowState, _engine: &Engine) {}

/// Looks for `SetChanged`, whose `added` counts the files that wait.
pub(super) fn event(_window: &mut WindowState, _event: &Event) {}

/// The button "4 new items" over the upper edge of the grid.
pub(super) fn show(
    _ui: &mut Ui,
    _cx: &ScreenCx<'_>,
    _browser: &mut BrowserState,
    _area: Rect,
    _out: &mut ScreenOut,
) {
}
