use egui::{Role, Sense, StrokeKind, Ui, Vec2, Widget, WidgetInfo, pos2, vec2};

use super::{Preview, accent, focus_ring, shows_focus, state, tooltip};
use crate::theme::{
    ControlKind, ControlLook, ControlState, Icon, TextStyle, Theme, radius, size, space, surface,
};

/// A button with a text. `ui.add_enabled` switches it off.
#[must_use = "add it with ui.add"]
pub struct Button<'a> {
    text: &'a str,
    kind: ControlKind,
    icon: Option<Icon>,
    min_width: f32,
    preview: Preview,
}

impl<'a> Button<'a> {
    pub fn new(text: &'a str) -> Self {
        Self {
            text,
            kind: ControlKind::Plain,
            icon: None,
            min_width: 0.0,
            preview: Preview::Live,
        }
    }

    pub fn kind(mut self, kind: ControlKind) -> Self {
        self.kind = kind;
        self
    }

    /// Before the text.
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn min_width(mut self, width: f32) -> Self {
        self.min_width = width;
        self
    }

    #[doc(hidden)]
    pub fn preview(mut self, preview: Preview) -> Self {
        self.preview = preview;
        self
    }
}

impl Widget for Button<'_> {
    fn ui(self, ui: &mut Ui) -> egui::Response {
        let theme = Theme::of(ui.ctx());
        let icon_width = self.icon.map_or(0.0, |_| size::ICON_ROW + space::S8);
        let around = 2.0 * space::S12 + icon_width;
        let room = (ui.available_width() - around).max(0.0);
        let style = TextStyle::BodyStrong;
        // The colour depends on the response, which needs the size first.
        let job = style.line(self.text, egui::Color32::PLACEHOLDER, room);
        let galley = ui.painter().layout_job(job);
        let width = (galley.size().x + around).max(self.min_width);
        let size = vec2(width, theme.control_height());
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        response.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), self.text));

        if ui.is_rect_visible(rect) {
            let look = theme.control(surface(ui), self.kind, state(&response, self.preview));
            paint_control(ui, rect, &look);
            let contents = galley.size().x + icon_width;
            let left = rect.center().x - contents / 2.0;
            if let Some(icon) = self.icon {
                let center = pos2(left + size::ICON_ROW / 2.0, rect.center().y);
                icon.paint(ui.painter(), center, size::ICON_ROW, look.icon);
            }
            let text = pos2(left + icon_width, rect.center().y - galley.size().y / 2.0);
            ui.painter().galley(text, galley, look.text);
            if shows_focus(&response, self.preview) {
                let ring = match self.kind {
                    ControlKind::Primary => theme.on(surface(ui)).text,
                    _ => accent(ui),
                };
                focus_ring(ui, rect, ring);
            }
        }
        response
    }
}

/// A square button with an icon only. The name is for the tooltip and for screen readers.
#[must_use = "add it with ui.add"]
pub struct IconButton<'a> {
    icon: Icon,
    name: &'a str,
    key: Option<&'a str>,
    on: Option<bool>,
    size: f32,
    icon_size: f32,
    preview: Preview,
}

impl<'a> IconButton<'a> {
    pub fn new(icon: Icon, name: &'a str) -> Self {
        Self {
            icon,
            name,
            key: None,
            on: None,
            size: size::CONTROL,
            icon_size: size::ICON_BUTTON,
            preview: Preview::Live,
        }
    }

    /// The key that does the same, as the user reads it: `Ctrl+W`. Shown in the tooltip.
    pub fn key(mut self, key: Option<&'a str>) -> Self {
        self.key = key;
        self
    }

    /// Makes it a switch. When it is on, give it the filled icon if there is one.
    pub fn on(mut self, on: bool) -> Self {
        self.on = Some(on);
        self
    }

    /// The size for the title strip.
    pub fn small(mut self) -> Self {
        self.size = size::STRIP_BUTTON;
        self.icon_size = size::ICON_ROW;
        self
    }

    /// The size of the play button.
    pub fn large(mut self) -> Self {
        self.size = size::PLAY_BUTTON;
        self
    }

    #[doc(hidden)]
    pub fn preview(mut self, preview: Preview) -> Self {
        self.preview = preview;
        self
    }
}

impl Widget for IconButton<'_> {
    fn ui(self, ui: &mut Ui) -> egui::Response {
        let theme = Theme::of(ui.ctx());
        let size = Vec2::splat(theme.size(self.size));
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        response.widget_info(|| match self.on {
            Some(on) => WidgetInfo::selected(Role::Button, ui.is_enabled(), on, self.name),
            None => WidgetInfo::labeled(Role::Button, ui.is_enabled(), self.name),
        });
        if ui.is_rect_visible(rect) {
            let state = match state(&response, self.preview) {
                ControlState::Rest if self.on == Some(true) => ControlState::Pressed,
                state => state,
            };
            let look = theme.control(surface(ui), ControlKind::Quiet, state);
            paint_control(ui, rect, &look);
            self.icon
                .paint(ui.painter(), rect.center(), self.icon_size, look.icon);
            if shows_focus(&response, self.preview) {
                focus_ring(ui, rect, accent(ui));
            }
        }
        if self.preview == Preview::Live {
            tooltip(&response, self.name, self.key);
        }
        response
    }
}

fn paint_control(ui: &Ui, rect: egui::Rect, look: &ControlLook) {
    ui.painter().rect(
        rect,
        radius::CONTROL,
        look.fill,
        look.border,
        StrokeKind::Inside,
    );
}

#[cfg(test)]
mod tests {
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable as _;

    use super::*;
    use crate::theme::{icon, install_bundled_fonts};

    fn harness<'a>(show: impl FnMut(&mut Ui, &mut u32) + 'a) -> Harness<'a, u32> {
        Harness::builder()
            .with_context_setup(|ctx| {
                install_bundled_fonts(ctx);
                Theme::default().apply(ctx);
            })
            .build_ui_state(show, 0)
    }

    #[test]
    fn a_click_and_the_keys_press_a_button() {
        let mut harness = harness(|ui, presses| {
            if ui.add(Button::new("Open folder")).clicked() {
                *presses += 1;
            }
        });
        harness.get_by_label("Open folder").click();
        harness.run();
        assert_eq!(*harness.state(), 1);
        harness.key_press(egui::Key::Tab);
        harness.run();
        assert!(harness.get_by_label("Open folder").is_focused());
        harness.key_press(egui::Key::Enter);
        harness.run();
        assert_eq!(*harness.state(), 2);
    }

    #[test]
    fn a_disabled_button_does_nothing() {
        let mut harness = harness(|ui, presses| {
            let button = IconButton::new(icon::X, "Close");
            *presses += u32::from(ui.add_enabled(false, button).clicked());
        });
        harness.get_by_label("Close").click();
        harness.run();
        assert_eq!(*harness.state(), 0);
    }

    #[test]
    fn a_tooltip_shows_the_key() {
        let mut harness = harness(|ui, _| {
            ui.add(IconButton::new(icon::X, "Close").key(Some("Ctrl+W")));
        });
        assert!(harness.query_by_label("Ctrl+W").is_none());
        harness.get_by_label("Close").hover();
        harness.run();
        assert!(harness.query_by_label("Ctrl+W").is_some());
    }

    #[test]
    fn a_tooltip_shows_at_once_for_the_keyboard() {
        let mut harness = harness(|ui, _| {
            ui.add(IconButton::new(icon::X, "Close").key(Some("Ctrl+W")));
        });
        harness.key_press(egui::Key::Tab);
        harness.run_steps(3);
        assert!(harness.query_by_label("Ctrl+W").is_some());
        harness.get_by_label("Close").hover();
    }

    #[test]
    fn buttons_keep_their_size_before_the_icons_arrive() {
        let width = |bundled: bool| {
            let mut harness = Harness::builder()
                .with_context_setup(move |ctx| {
                    let stage = crate::theme::FontStage::First;
                    crate::theme::install_fonts(ctx, stage);
                    if bundled {
                        install_bundled_fonts(ctx);
                    }
                    Theme::default().apply(ctx);
                })
                .build_ui(|ui| {
                    ui.add(IconButton::new(icon::X, "Close"));
                });
            harness.run();
            harness.get_by_label("Close").rect().size()
        };
        assert_eq!(width(false), width(true));
    }
}
