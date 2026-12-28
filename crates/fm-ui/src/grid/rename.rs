//! The name of a cell as a field.

use egui::{Rect, Ui};
use fm_core::ItemId;

/// A name that is being changed. Lives in [`GridState::rename`](super::GridState::rename).
#[derive(Clone, Debug, PartialEq)]
pub struct Rename {
    pub item: ItemId,
    pub text: String,
    /// Why the name was refused, below the field.
    pub error: Option<String>,
}

/// How the field was left.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RenameEvent {
    /// Enter, or Tab when `next` is true: then the next item gets the field.
    Keep {
        next: bool,
    },
    Drop,
}

impl Rename {
    /// `place` is the line of the name, which may be cut off by the end of the grid at `area`.
    pub(super) fn show(&mut self, _ui: &Ui, _area: Rect, _place: Rect) -> Option<RenameEvent> {
        None
    }
}
