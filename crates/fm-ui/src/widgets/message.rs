use egui::{Align, Layout, Ui, vec2};

use super::{Button, Text, aligned_row};
use crate::theme::{ControlKind, Icon, TextRole, TextStyle, Theme, size, space, surface};

/// The page in place of the media: an empty folder, an unknown format, a damaged file. The text
/// names the file or the place and says what happened.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Message {
    pub icon: Option<Icon>,
    pub title: String,
    pub text: Option<String>,
    /// A technical reason, in muted text.
    pub detail: Option<String>,
    /// One or two.
    pub actions: Vec<String>,
}

impl Message {
    /// Draws into the middle of the space there is. Returns the index of the action that was
    /// pressed.
    pub fn show(&self, ui: &mut Ui) -> Option<usize> {
        let area = ui.available_rect_before_wrap();
        let id = ui.scope_id().with("message height");
        // The height is known after the first pass, which egui repeats when it was wrong.
        let height: f32 = ui.data(|data| data.get_temp(id)).unwrap_or(0.0);
        let width = size::MESSAGE.min(area.width() - space::S32);
        let place = egui::Rect::from_center_size(area.center(), vec2(width, height));
        let builder = egui::UiBuilder::new()
            .max_rect(place)
            .layout(Layout::top_down(Align::Center));
        let shown = ui.scope_builder(builder, |ui| self.contents(ui));
        let used = shown.response.rect.height();
        if (used - height).abs() > 0.5 {
            ui.data_mut(|data| data.insert_temp(id, used));
            ui.ctx().request_discard("a new message");
        }
        shown.inner
    }

    fn contents(&self, ui: &mut Ui) -> Option<usize> {
        ui.spacing_mut().item_spacing = vec2(space::S8, 0.0);
        if let Some(icon) = self.icon {
            let sides = vec2(size::ICON_STATE, size::ICON_STATE);
            let (rect, _) = ui.allocate_exact_size(sides, egui::Sense::hover());
            let color = Theme::of(ui.ctx()).on(surface(ui)).text_muted;
            icon.paint(ui.painter(), rect.center(), size::ICON_STATE, color);
            ui.add_space(space::S12);
        }
        ui.add(Text::new(&self.title).style(TextStyle::State).wrap());
        for (text, role) in [
            (&self.text, TextRole::Secondary),
            (&self.detail, TextRole::Muted),
        ] {
            if let Some(text) = text {
                ui.add_space(space::S4);
                ui.add(Text::new(text).role(role).wrap());
            }
        }
        if self.actions.is_empty() {
            return None;
        }
        ui.add_space(space::S16);
        aligned_row(ui, Align::Center, |ui| {
            let mut pressed = None;
            for (index, action) in self.actions.iter().enumerate() {
                let kind = match index {
                    0 => ControlKind::Primary,
                    _ => ControlKind::Plain,
                };
                if ui.add(Button::new(action).kind(kind)).clicked() {
                    pressed = Some(index);
                }
            }
            pressed
        })
    }
}
