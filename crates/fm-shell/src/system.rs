//! What the system is told about playback: that the screen stays on, and what its media panel
//! shows. Batch 6.

use crate::window::AppWindow;

/// One for the program.
#[derive(Default)]
pub(crate) struct System {}

impl System {
    /// After each turn of the loop. Keep what was told last, so that only changes reach the system.
    /// `window.state.viewer.film` says what plays.
    pub fn follow(&mut self, _windows: &[AppWindow]) {}
}
