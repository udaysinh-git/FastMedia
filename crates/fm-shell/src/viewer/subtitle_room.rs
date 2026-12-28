//! Keeps subtitles clear of the controller and of the edges of the window. Batch 3.

use super::{SyncCx, Wake};
use crate::state::WindowState;

/// Once per frame, after the controller has got its place: `controls.height()` and the camera of
/// the stage say what is covered.
pub(super) fn follow(_window: &mut WindowState, _cx: &SyncCx<'_>, _wake: &mut Wake) {}
