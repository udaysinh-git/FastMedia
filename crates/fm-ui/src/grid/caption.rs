//! The text below the picture of a cell.

use egui::{Painter, Rect, pos2};

use super::CellLook;
use crate::text::fit_name;
use crate::theme::{TextStyle, Theme, icon, space};

/// Side of the sign for playing.
const MARK: f32 = 10.0;
/// Side of the sign for a damaged file or one in the cloud.
const SIGN: f32 = 14.0;

pub(super) struct Caption<'a> {
    pub name: &'a str,
    pub look: &'a CellLook,
    pub selected: bool,
    pub hovered: bool,
    /// There is room for the detail below the name.
    pub two_lines: bool,
}

impl Caption<'_> {
    /// `area` is the line of the name.
    pub fn paint(&self, painter: &Painter, theme: &Theme, area: Rect) {
        let color = &theme.color;
        let (style, ink) = if self.selected {
            (TextStyle::BodyStrong, color.text)
        } else if self.hovered {
            (TextStyle::Small, color.text)
        } else {
            (TextStyle::Small, color.text_muted)
        };
        // The name is centred in what the signs and texts at the right leave.
        let mut room = area;
        if let Some(sign) = self.look.sign {
            let at = pos2(room.right() - SIGN / 2.0, area.center().y);
            sign.paint(painter, at, SIGN, color.text_secondary);
            room.max.x -= SIGN + space::S4;
        }
        let is_length = self.look.length.is_some();
        if let Some(text) = self.look.length.as_ref().or(self.look.badge.as_ref()) {
            let job = TextStyle::Small.line(text.as_str(), color.text_muted, f32::INFINITY);
            let galley = painter.layout_job(job);
            let left = room.right() - galley.size().x;
            let at = pos2(left, area.top() + (area.height() - galley.size().y) / 2.0);
            painter.galley(at, galley, color.text_muted);
            room.max.x = left - space::S4;
            if is_length {
                let sign = pos2(left - space::S2 - MARK / 2.0, area.center().y);
                icon::PLAY_FILL.paint(painter, sign, MARK, color.text_muted);
                room.max.x -= space::S2 + MARK;
            }
        }
        let line = |text: &str, style: TextStyle, area: Rect, ink| {
            let galley = painter.layout_job(style.line(text, ink, f32::INFINITY));
            let at = area.center() - galley.size() / 2.0;
            painter.galley(at, galley, ink);
        };
        let fitted = fit_name(painter.ctx(), self.name, style, room.width());
        line(&fitted.text, style, room, ink);
        if let Some(detail) = self.look.detail.as_ref().filter(|_| self.two_lines) {
            let style = TextStyle::Figure;
            let mut below = area;
            below.min.y = area.bottom();
            below.max.y = area.bottom() + style.line_height();
            line(detail, style, below, color.text_muted);
        }
    }
}
