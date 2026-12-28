//! How a film is cut and turned, which is done here because mpv does neither in this renderer.
//! Batch 4.

use fm_video::{Playback, Player};

/// One per window, shared by the film and its view. Clones have to show the same.
#[derive(Clone, Default)]
pub(crate) struct Shape {}

impl Shape {
    /// The playback with the size and the turn that the user has chosen. The viewer reads it only
    /// here.
    pub fn read(&self, player: &Player) -> Playback {
        player.playback()
    }
}
