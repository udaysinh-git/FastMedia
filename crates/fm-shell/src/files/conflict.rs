//! The dialog for a name that exists: both files side by side.

use std::sync::Arc;

use fm_engine::{Conflict, Engine, OpId};

use crate::screen::{ScreenCx, ScreenOut};
use crate::state::WindowState;

#[derive(Default)]
pub(super) struct State {}

/// The operation waits. Until there is a dialog it is stopped, so that nothing is replaced.
pub(super) fn asked(
    _window: &mut WindowState,
    engine: &Engine,
    op: OpId,
    _conflict: &Arc<Conflict>,
) {
    engine.send(fm_engine::Command::CancelOp(op));
}

pub(super) fn show(_ui: &mut egui::Ui, _cx: &ScreenCx<'_>, _out: &mut ScreenOut) {}
