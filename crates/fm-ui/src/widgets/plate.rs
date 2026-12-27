use egui::{InnerResponse, Margin, Ui, vec2};

use super::Text;
use crate::theme::{Surface, TextStyle, Theme, on_surface, radius, size, space};

/// A floating plate over the media: the controller bar and everything like it. Its contents use the
/// colours of an overlay.
pub fn plate<R>(
    ui: &mut Ui,
    margin: impl Into<Margin>,
    contents: impl FnOnce(&mut Ui) -> R,
) -> InnerResponse<R> {
    Theme::of(ui.ctx())
        .plate(margin)
        .show(ui, |ui| on_surface(ui, Surface::Overlay, contents))
}

/// One line on a plate 24 high, as for the name and counter in full screen or for a new volume. It
/// has no shadow, since it lies flat on the media.
pub fn text_plate(ui: &mut Ui, text: &str) -> egui::Response {
    let style = TextStyle::Small;
    let above = (size::PLATE - style.line_height()) / 2.0;
    let fill = Theme::of(ui.ctx()).on(Surface::Overlay).overlay;
    egui::Frame::NONE
        .fill(fill)
        .corner_radius(radius::CONTROL)
        .inner_margin(Margin::from(vec2(space::S8, above)))
        .show(ui, |ui| {
            on_surface(ui, Surface::Overlay, |ui| {
                ui.add(Text::new(text).style(style))
            })
        })
        .inner
}
