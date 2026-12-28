//! The menu of a right click in the viewer. Batch 1.

use super::ViewerState;
use crate::commands::{NOT_YET, Outcome};

/// For `view.context_menu`, from a right click, Shift+F10 and the Menu key. After a click
/// `viewer.anchor` has the place of the pointer, in physical pixels.
pub(crate) fn open(_viewer: &mut ViewerState) -> Outcome {
    Outcome::Refused(NOT_YET)
}
