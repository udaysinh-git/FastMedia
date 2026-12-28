//! The card that tells more about the cell under the pointer.

use egui::{Rect, Ui};

/// What the card says about one item.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HoverCard {
    /// Whole, on as many lines as it needs.
    pub name: String,
    pub facts: Vec<String>,
}

impl HoverCard {
    /// Beside the picture of a cell, inside the window.
    pub fn show(&self, _ui: &Ui, _beside: Rect) {}
}
