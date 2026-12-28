//! Tools that change a picture: crop, resize, adjust, send. Batch 8. While one is open,
//! `WindowState::layers` has `Layer::Tool`, so Esc closes it.

use egui::Ui;

use crate::commands::Contexts;
use crate::media::{Handled, PointerEvent, ViewCx};
use crate::screen::{ScreenCx, ScreenOut};
use crate::state::{Layer, WindowState};

mod adjust;
mod crop;
mod draw;
mod resize;
mod save;
mod save_as;
mod send;
mod sound;

/// Its own, in `viewer.parts.tools`.
#[derive(Default)]
pub(crate) struct State {}

/// Its keys come before those of the picture.
pub(super) fn contexts(window: &WindowState) -> Contexts {
    if window.layers.contains(&Layer::Tool) {
        Contexts::TOOL
    } else {
        Contexts::empty()
    }
}

/// Asked before the view. Called only while a tool is open.
pub(crate) fn pointer(_state: &mut State, _event: &PointerEvent, _cx: &mut ViewCx<'_>) -> Handled {
    Handled::No
}

/// In each pass of egui, over the picture.
pub(super) fn show(_ui: &mut Ui, _cx: &ScreenCx<'_>, _out: &mut ScreenOut) {}
