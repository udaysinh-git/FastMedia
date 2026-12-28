//! What plays after a file, and in which order. Batch 5.

use super::{SyncCx, ViewerState, Wake};
use crate::state::WindowState;

/// Once per frame, after the player has got the file in focus.
pub(super) fn follow(_window: &mut WindowState, _cx: &SyncCx<'_>, _wake: &mut Wake) {}

/// Stops a film or a song, so that its file can be moved or deleted. It opens again in the next
/// frame if it is still in focus.
// For batch 7.
#[allow(dead_code)]
pub(crate) fn close_file(viewer: &mut ViewerState) {
    super::video::leave(viewer);
}
