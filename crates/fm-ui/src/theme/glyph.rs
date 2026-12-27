use egui::{Align2, Color32, FontId, Painter, Pos2};

use super::fonts;

/// One picture of the icon font. The constants are in [`super::icon`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct Icon {
    pub(super) glyph: char,
    pub(super) fill: bool,
}

impl Icon {
    pub(super) const fn new(glyph: char) -> Self {
        Self { glyph, fill: false }
    }

    /// The filled form, for on states.
    pub(super) const fn filled(glyph: char) -> Self {
        Self { glyph, fill: true }
    }

    /// Draws into a square with sides of `size`. Before the icon font is there it draws nothing,
    /// so the layout is the same as later.
    pub fn paint(self, painter: &Painter, center: Pos2, size: f32, color: Color32) {
        if !fonts::has_icons(painter.ctx()) {
            return;
        }
        let font = FontId::new(size, fonts::icon_family(self.fill));
        painter.text(center, Align2::CENTER_CENTER, self.glyph, font, color);
    }
}
