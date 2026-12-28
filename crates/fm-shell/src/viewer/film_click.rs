//! What a click on a film does. Batch 17.

use crate::media::{Handled, PointerEvent, ViewCx};

/// Asked before the view does anything with the event. `None` leaves it to the view.
pub(super) fn pointer(_event: &PointerEvent, _cx: &mut ViewCx<'_>) -> Option<Handled> {
    None
}
