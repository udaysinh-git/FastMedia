//! A field that finds places, pins and the last folders.

use egui::Ui;

use super::BrowserState;
use crate::commands::{CommandDef, Contexts};
use crate::screen::{ScreenCx, ScreenOut};
use crate::state::WindowState;

pub(crate) const COMMANDS: &[CommandDef] = &[CommandDef::planned("places.go", Contexts::BROWSER)];

#[derive(Default)]
pub(crate) struct State {}

/// The window shows a new folder: `window.browser.folder()`. For the list of the last folders.
pub(super) fn visited(_window: &WindowState) {}

pub(super) fn show(
    _ui: &mut Ui,
    _cx: &ScreenCx<'_>,
    _browser: &mut BrowserState,
    _out: &mut ScreenOut,
) {
}

/// Esc.
pub(super) fn dismiss(_browser: &mut BrowserState) -> bool {
    false
}
