use egui::text::CCursorRange;
use egui::{
    Align, Align2, EventFilter, Frame, Id, Layout, Margin, Rect, Response, Stroke, TextEdit, Ui,
    UiBuilder, vec2,
};

use super::{Preview, accent, focus_ring};
use crate::theme::{Colors, TextStyle, Theme, radius, surface};

/// The editable line inside of a control, with the frame that all fields share.
pub(super) struct Line<'a> {
    pub id: Id,
    /// For screen readers.
    pub name: &'a str,
    pub hint: &'a str,
    /// What is typed does not fit.
    pub wrong: bool,
    /// Free at the left and at the right, for an icon or a unit.
    pub around: [f32; 2],
    pub align: Align2,
    /// Whether Esc stays with the field. Otherwise it takes the focus away.
    pub escape: bool,
    pub preview: Preview,
}

impl Line<'_> {
    /// Fills `rect`, which the caller has allocated.
    pub fn show(self, ui: &mut Ui, rect: Rect, text: &mut String) -> Response {
        let theme = Theme::of(ui.ctx());
        let color = theme.on(surface(ui));
        let hovered = self.preview == Preview::Hover || was_hovered(ui, self.id);
        let line = theme.line_width();
        let above = ((rect.height() - TextStyle::Body.line_height()) / 2.0 - line).round() as i8;
        let [left, right] = self.around.map(|room| (room - line).round() as i8);
        let frame = Frame::NONE
            .fill(color.window)
            .stroke(field_border(&theme, &color, self.wrong, hovered))
            .corner_radius(radius::CONTROL)
            .inner_margin(Margin {
                left,
                right,
                top: above,
                bottom: above,
            });
        let hint = egui::RichText::new(self.hint)
            .font(TextStyle::Body.font())
            .color(color.text_muted);
        let layout = Layout::left_to_right(Align::Center);
        let builder = UiBuilder::new()
            .id_salt(self.id)
            .max_rect(rect)
            .layout(layout);
        let mut child = ui.new_child(builder);
        let edit = TextEdit::singleline(text)
            .id(self.id)
            .font(TextStyle::Body.font())
            .text_color(color.text)
            .hint_text(hint)
            .align(self.align)
            .event_filter(EventFilter {
                horizontal_arrows: true,
                escape: self.escape,
                ..EventFilter::default()
            })
            .frame(frame)
            .desired_width(rect.width())
            .min_size(vec2(0.0, rect.height()));
        let response = child.add(edit).accessible_name(self.name);
        if response.has_focus() || self.preview == Preview::Focus {
            focus_ring(ui, rect, accent(ui));
        }
        response
    }
}

/// The border of everything that takes text.
pub(super) fn field_border(theme: &Theme, color: &Colors, wrong: bool, hovered: bool) -> Stroke {
    let border = if wrong {
        color.danger
    } else if hovered {
        color.text_secondary
    } else {
        color.line_strong
    };
    Stroke::new(theme.line_width(), border)
}

/// A field draws its frame before it knows its response, so this is that of the last pass.
pub(super) fn was_hovered(ui: &Ui, id: Id) -> bool {
    ui.ctx()
        .read_response(id)
        .is_some_and(|response| response.hovered())
}

/// Marks all of a text, so that typing replaces it.
pub(super) fn select_all(ui: &Ui, id: Id, text: &str) {
    let mut state = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
    let all = CCursorRange::select_all_str(text);
    state.cursor.set_char_range(Some(all));
    TextEdit::store_state(ui.ctx(), id, state);
    ui.ctx().request_repaint();
}
