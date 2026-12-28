//! What the user hears when an operation has ended, with a button to undo it.

use fm_engine::{Engine, FileReport};

use crate::state::WindowState;

#[derive(Default)]
pub(super) struct State {}

/// Every operation ends here, also one that has failed or was stopped.
pub(super) fn done(_window: &mut WindowState, _engine: &Engine, _report: &FileReport) {}
