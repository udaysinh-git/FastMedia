//! The viewer: title strip contents, canvas, status line and error states. M1.10 fills this folder.

use fm_core::{Demand, Size};
use fm_engine::{Engine, Event};

use crate::media::MediaView;
use crate::screen::{RenderCx, ScreenCx, ScreenOut};
use crate::state::WindowState;

/// The part of [`WindowState`] that only the viewer changes.
#[derive(Default)]
pub struct ViewerState {
    /// The item on screen. `None` in the browser and before the first file is known.
    pub view: Option<Box<dyn MediaView>>,
}

/// Runs inside a pass of egui, in every mode with a viewer. Everything it shows is an
/// `egui::Area` of order `Middle` or higher, so the marker split puts it into the chrome layer.
pub fn draw(_ui: &mut egui::Ui, _cx: &ScreenCx<'_>, _out: &mut ScreenOut) {}

/// Takes in one event of the engine, for instance a set that was opened or better pixels. The loop
/// calls it for every window after `Engine::drain`.
pub fn event(_window: &mut WindowState, _event: &Event, _engine: &Engine) {}

/// Makes `ViewerState::view` fit `WindowState::focus`: picks the view for the kind of the item and
/// names the picture to draw. The loop calls it in each frame before `MediaSurface::prepare`, so it
/// has to be cheap when nothing has changed. After a device loss the loop sets the view to `None`.
pub fn sync(_window: &mut WindowState, _engine: &Engine, _render: Option<RenderCx<'_>>) {}

/// What the window wants from the engine. `canvas` is in physical pixels. The loop fills in
/// `Demand::rev` and sends the demand when anything else in it has changed.
pub fn demand(_window: &WindowState, _canvas: Size) -> Option<Demand> {
    None
}
