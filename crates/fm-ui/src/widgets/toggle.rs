use egui::{Rect, Response, Role, Sense, StrokeKind, Ui, Vec2, Widget, WidgetInfo, pos2, vec2};

use super::{Preview, accent, ring, shows_focus, state};
use crate::theme::{ControlKind, Theme, space, surface};

const PILL: Vec2 = vec2(36.0, 20.0);
const KNOB: f32 = 14.0;

/// A switch for a setting that applies at once. The side of the knob tells the state, not only the
/// colour. It jumps, as every change of a state does.
#[must_use = "add it with ui.add"]
pub struct Toggle<'a> {
    name: &'a str,
    on: &'a mut bool,
    preview: Preview,
}

impl<'a> Toggle<'a> {
    /// The name is for screen readers. The text beside the switch belongs to its row.
    pub fn new(name: &'a str, on: &'a mut bool) -> Self {
        Self {
            name,
            on,
            preview: Preview::Live,
        }
    }

    #[doc(hidden)]
    pub fn preview(mut self, preview: Preview) -> Self {
        self.preview = preview;
        self
    }
}

impl Widget for Toggle<'_> {
    /// The response is changed after a click, Space or Enter.
    fn ui(self, ui: &mut Ui) -> Response {
        let theme = Theme::of(ui.ctx());
        let height = theme.size(space::S24);
        let room = vec2(theme.size(PILL.x).max(PILL.x), height);
        let (rect, mut response) = ui.allocate_exact_size(room, Sense::click());
        if response.clicked() {
            *self.on = !*self.on;
            response.mark_changed();
        }
        let on = *self.on;
        response.widget_info(|| WidgetInfo::selected(Role::Switch, ui.is_enabled(), on, self.name));

        // At the right end of a wider target, where the other controls of a page end.
        let corner = pos2(rect.right() - PILL.x, rect.center().y - PILL.y / 2.0);
        let pill = Rect::from_min_size(corner, PILL);
        let kind = if on {
            ControlKind::Primary
        } else {
            ControlKind::Plain
        };
        let look = theme.control(surface(ui), kind, state(&response, self.preview));
        let painter = ui.painter();
        painter.rect(
            pill,
            PILL.y / 2.0,
            look.fill,
            look.border,
            StrokeKind::Inside,
        );
        let side = PILL.y / 2.0;
        let x = if on {
            pill.right() - side
        } else {
            pill.left() + side
        };
        painter.circle_filled(pos2(x, pill.center().y), KNOB / 2.0, look.icon);
        if shows_focus(&response, self.preview) {
            ring(ui, pill, PILL.y / 2.0, accent(ui));
        }
        response
    }
}

#[cfg(test)]
mod tests {
    use egui::Key;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable as _;

    use super::*;

    fn harness(enabled: bool) -> Harness<'static, bool> {
        Harness::builder()
            .with_context_setup(|ctx| Theme::default().apply(ctx))
            .build_ui_state(
                move |ui, on: &mut bool| {
                    ui.add_enabled(enabled, Toggle::new("Names", on));
                },
                false,
            )
    }

    #[test]
    fn the_pointer_and_the_keys_flip_it() {
        let mut harness = harness(true);
        harness.get_by_role_and_label(Role::Switch, "Names").click();
        harness.run();
        assert!(*harness.state());
        harness.key_press(Key::Tab);
        harness.run();
        harness.key_press(Key::Space);
        harness.run();
        assert!(!*harness.state());
        harness.key_press(Key::Enter);
        harness.run();
        assert!(*harness.state());
    }

    #[test]
    fn it_stays_when_it_is_off_limits() {
        let mut harness = harness(false);
        harness.get_by_label("Names").click();
        harness.run();
        assert!(!*harness.state());
    }
}
