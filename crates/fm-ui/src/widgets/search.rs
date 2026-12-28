use egui::{Align2, Id, Key, Rect, Response, Role, Sense, Ui, WidgetInfo, pos2, vec2};

use super::Preview;
use super::line::Line;
use crate::t;
use crate::theme::{ControlKind, ControlState, Theme, icon, size, space, surface};

/// A field that narrows down a list. Its first Esc clears it, the next one goes on to the page.
#[must_use = "call show"]
pub struct SearchField<'a> {
    id: Id,
    name: &'a str,
    text: &'a mut String,
    preview: Preview,
}

impl<'a> SearchField<'a> {
    /// The name also stands in the empty field. `id` lets the caller give it the focus.
    pub fn new(id: Id, name: &'a str, text: &'a mut String) -> Self {
        Self {
            id,
            name,
            text,
            preview: Preview::Live,
        }
    }

    #[doc(hidden)]
    pub fn preview(mut self, preview: Preview) -> Self {
        self.preview = preview;
        self
    }

    /// As wide as the space there is. The response is changed when the text is another one.
    pub fn show(self, ui: &mut Ui) -> Response {
        let height = Theme::of(ui.ctx()).control_height();
        let size = vec2(ui.available_width(), height);
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        self.show_in(ui, rect)
    }

    pub(super) fn show_in(self, ui: &mut Ui, rect: Rect) -> Response {
        let theme = Theme::of(ui.ctx());
        let color = theme.on(surface(ui));
        let filled = !self.text.is_empty();
        let clear = filled
            && ui.memory(|memory| memory.has_focus(self.id))
            && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::Escape));
        let line = Line {
            id: self.id,
            name: self.name,
            hint: self.name,
            wrong: false,
            around: [
                space::S8 + size::ICON_ROW + space::S8,
                space::S8 + size::ICON_ROW + space::S4,
            ],
            align: Align2::LEFT_CENTER,
            escape: filled,
            preview: self.preview,
        };
        let mut response = line.show(ui, rect, self.text);
        let at = pos2(
            rect.left() + space::S8 + size::ICON_ROW / 2.0,
            rect.center().y,
        );
        icon::MAGNIFYING_GLASS.paint(ui.painter(), at, size::ICON_ROW, color.text_secondary);
        let mut cleared = clear;
        if filled {
            let center = pos2(rect.right() - space::S16, rect.center().y);
            let target = Rect::from_center_size(center, vec2(space::S24, rect.height()));
            let button = ui.interact(target, self.id.with("clear"), Sense::CLICK);
            let name = t!("kit-search-clear");
            button.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), &name));
            let state = super::state(&button, Preview::Live);
            let look = theme.control(surface(ui), ControlKind::Quiet, state);
            if state != ControlState::Rest {
                let back = Rect::from_center_size(center, vec2(space::S24, space::S24));
                ui.painter()
                    .rect_filled(back, crate::theme::radius::CONTROL, look.fill);
            }
            icon::X.paint(ui.painter(), center, size::ICON_ROW, look.icon);
            cleared |= button.clicked();
        }
        if cleared {
            self.text.clear();
            response.mark_changed();
            response.request_focus();
            ui.ctx().request_repaint();
        }
        response
    }
}

#[cfg(test)]
mod tests {
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable as _;

    use super::*;
    use crate::theme::install_bundled_fonts;

    fn harness() -> Harness<'static, (String, u32)> {
        Harness::builder()
            .with_context_setup(|ctx| {
                install_bundled_fonts(ctx);
                Theme::default().apply(ctx);
            })
            .build_ui_state(
                |ui, (text, escapes): &mut (String, u32)| {
                    let id = Id::unique("search");
                    SearchField::new(id, "Search settings", text).show(ui);
                    let page = |input: &egui::InputState| input.key_pressed(Key::Escape);
                    *escapes += u32::from(ui.input(page));
                },
                Default::default(),
            )
    }

    #[test]
    fn the_first_esc_clears_and_the_second_goes_on() {
        let mut harness = harness();
        harness.key_press(Key::Tab);
        harness.run();
        harness.get_by_label("Search settings").type_text("thumb");
        harness.run();
        assert_eq!(harness.state().0, "thumb");
        harness.key_press(Key::Escape);
        harness.run();
        assert_eq!(*harness.state(), (String::new(), 0));
        assert!(harness.get_by_label("Search settings").is_focused());
        harness.key_press(Key::Escape);
        harness.run();
        assert_eq!(harness.state().1, 1);
    }

    #[test]
    fn the_cross_clears() {
        let mut harness = harness();
        harness.state_mut().0 = "thumb".to_owned();
        harness.run();
        harness.get_by_label("Clear").click();
        harness.run();
        assert_eq!(harness.state().0, "");
        assert!(harness.query_by_label("Clear").is_none());
    }
}
