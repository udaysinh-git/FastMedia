//! What stands in the middle of the viewer while music plays: the place of the cover, the title and
//! who made it.

use egui::{Rect, Role, Sense, Ui, WidgetInfo, pos2};

use crate::theme::{TextStyle, Theme, icon, radius, space};
use crate::widgets::tooltip;

/// Where there is no cover.
const ICON: f32 = 48.0;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AudioModel {
    pub title: String,
    pub artist: Option<String>,
    pub album: Option<String>,
    /// Draws a plate with an icon. The cover itself is no part of the interface.
    pub no_cover: bool,
}

/// The two rectangles in points. The theme is one for the canvas behind the text.
pub fn audio(ui: &Ui, theme: &Theme, model: &AudioModel, cover: Rect, text: Rect) {
    let color = &theme.color;
    if model.no_cover {
        let painter = ui.painter();
        painter.rect_filled(cover, radius::COVER, color.panel);
        icon::MUSIC_NOTE.paint(painter, cover.center(), ICON, color.text_muted);
    }
    let parts = [model.artist.as_deref(), model.album.as_deref()];
    let who: Vec<&str> = parts.into_iter().flatten().collect();
    let who = who.join(", ");
    let mut lines = vec![(model.title.as_str(), TextStyle::Title, color.text)];
    if !who.is_empty() {
        lines.push((&who, TextStyle::Body, color.text_secondary));
    }
    let height: f32 = lines.iter().map(|(_, style, _)| style.line_height()).sum();
    let height = height + space::S4 * (lines.len() - 1) as f32;
    let mut top = text.center().y - height / 2.0;
    for (line, style, ink) in lines {
        let galley = ui.painter().layout_job(style.line(line, ink, text.width()));
        let place = Rect::from_min_size(pos2(text.left(), top), galley.size());
        let response = ui.interact(place, ui.scope_id().with(line), Sense::hover());
        response.widget_info(|| WidgetInfo::labeled(Role::Label, true, line));
        let cut = galley.elided;
        ui.painter().galley(place.min, galley, ink);
        if cut {
            tooltip(&response, line, None);
        }
        top += style.line_height() + space::S4;
    }
}
