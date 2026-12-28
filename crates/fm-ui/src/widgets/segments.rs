use egui::{CornerRadius, Key, Rect, Role, Sense, StrokeKind, Ui, WidgetInfo, pos2, vec2};

use super::{Preview, Reply, accent, focus_ring, presses, shows_focus, state};
use crate::theme::{ControlKind, ControlState, TextStyle, Theme, radius, space, surface};

/// Two or three short choices in one frame, all of them in sight. Left and Right change it.
#[must_use = "call show"]
pub struct Segments<'a> {
    name: &'a str,
    choices: &'a [&'a str],
    chosen: usize,
    preview: Preview,
}

impl<'a> Segments<'a> {
    pub fn new(name: &'a str, choices: &'a [&'a str], chosen: usize) -> Self {
        Self {
            name,
            choices,
            chosen,
            preview: Preview::Live,
        }
    }

    /// Hover and press show on the last choice.
    #[doc(hidden)]
    pub fn preview(mut self, preview: Preview) -> Self {
        self.preview = preview;
        self
    }

    /// The value is the index of another choice, once.
    pub fn show(self, ui: &mut Ui) -> Reply<usize> {
        let theme = Theme::of(ui.ctx());
        let painter = ui.painter();
        // Every choice has room for the strong text, so nothing shifts with a change.
        let mut widths: Vec<f32> = self
            .choices
            .iter()
            .map(|text| {
                let job =
                    TextStyle::BodyStrong.line(*text, egui::Color32::PLACEHOLDER, f32::INFINITY);
                (painter.layout_job(job).size().x + 2.0 * space::S12).ceil()
            })
            .collect();
        let wanted: f32 = widths.iter().sum();
        let share = (ui.available_width() / wanted.max(1.0)).min(1.0);
        for width in &mut widths {
            *width = (*width * share).floor();
        }
        let size = vec2(widths.iter().sum(), theme.control_height());
        let (rect, response) = ui.allocate_exact_size(size, Sense::focusable_noninteractive());

        let mut chosen = self.chosen;
        if response.has_focus() {
            // Up and Down still go to the rows above and below.
            ui.memory_mut(|memory| {
                let filter = egui::EventFilter {
                    horizontal_arrows: true,
                    ..Default::default()
                };
                memory.set_focus_lock_filter(response.id, filter);
            });
            let last = self.choices.len().saturating_sub(1);
            chosen = (chosen + presses(ui, Key::ArrowRight)).min(last);
            chosen = chosen.saturating_sub(presses(ui, Key::ArrowLeft));
        }
        let mut parts = Vec::with_capacity(widths.len());
        let mut left = rect.left();
        for (index, width) in widths.iter().enumerate() {
            let part = Rect::from_min_size(pos2(left, rect.top()), vec2(*width, rect.height()));
            left = part.right();
            let shown = ui.interact(part, response.id.with(index), Sense::CLICK);
            if shown.clicked() {
                chosen = index;
            }
            parts.push((part, shown));
        }

        let color = theme.on(surface(ui));
        let frame = theme.control(surface(ui), ControlKind::Plain, ControlState::Rest);
        let line = frame.border.width;
        for (index, (part, shown)) in parts.iter().enumerate() {
            let text = self.choices.get(index).copied().unwrap_or_default();
            let is_chosen = index == chosen;
            shown.widget_info(|| {
                WidgetInfo::selected(Role::RadioButton, ui.is_enabled(), is_chosen, text)
            });
            let preview = if index + 1 == parts.len() {
                self.preview
            } else {
                Preview::Live
            };
            let state = if is_chosen {
                ControlState::Pressed
            } else {
                state(shown, preview)
            };
            let look = theme.control(surface(ui), ControlKind::Quiet, state);
            let first = index == 0;
            let last = index + 1 == parts.len();
            let inner = (radius::CONTROL - line).max(0.0) as u8;
            let corners = CornerRadius {
                nw: if first { inner } else { 0 },
                sw: if first { inner } else { 0 },
                ne: if last { inner } else { 0 },
                se: if last { inner } else { 0 },
            };
            let mut fill = part.shrink2(vec2(0.0, line));
            fill.min.x += if first { line } else { 0.0 };
            fill.max.x -= if last { line } else { 0.0 };
            let painter = ui.painter();
            painter.rect(fill, corners, look.fill, look.border, StrokeKind::Inside);
            // A line keeps two choices apart where no fill does.
            if !first && !is_chosen && index != chosen + 1 {
                let stroke = egui::Stroke::new(theme.line_width(), color.line);
                painter.vline(part.left(), fill.shrink(space::S8).y_range(), stroke);
            }
            let style = if is_chosen {
                TextStyle::BodyStrong
            } else {
                TextStyle::Body
            };
            let ink = if is_chosen || state != ControlState::Rest {
                look.text
            } else {
                color.text_secondary
            };
            let galley = painter.layout_job(style.line(text, ink, part.width() - space::S8));
            painter.galley(part.center() - galley.size() / 2.0, galley, ink);
        }
        ui.painter()
            .rect_stroke(rect, radius::CONTROL, frame.border, StrokeKind::Inside);
        if shows_focus(&response, self.preview) {
            focus_ring(ui, rect, accent(ui));
        }
        let text = self.choices.get(chosen).copied().unwrap_or_default();
        response.widget_info(|| {
            let mut info = WidgetInfo::labeled(Role::RadioGroup, ui.is_enabled(), self.name);
            info.current_text_value = Some(text.to_owned());
            info
        });
        let value = (chosen != self.chosen).then_some(chosen);
        Reply { response, value }
    }
}

#[cfg(test)]
mod tests {
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable as _;

    use super::*;
    use crate::theme::install_bundled_fonts;

    #[test]
    fn a_click_and_the_arrows_choose() {
        let mut harness = Harness::builder()
            .with_context_setup(|ctx| {
                install_bundled_fonts(ctx);
                Theme::default().apply(ctx);
            })
            .build_ui_state(
                |ui, chosen: &mut usize| {
                    let segments = Segments::new("Theme", &["System", "Dark", "Light"], *chosen);
                    *chosen = segments.show(ui).value.unwrap_or(*chosen);
                },
                0,
            );
        harness.get_by_label("Light").click();
        harness.run();
        assert_eq!(*harness.state(), 2);
        harness.key_press(Key::Tab);
        harness.run();
        assert!(harness.get_by_label("Theme").is_focused());
        harness.key_press(Key::ArrowLeft);
        harness.run();
        assert_eq!(*harness.state(), 1);
        harness.key_press(Key::ArrowRight);
        harness.run();
        // The end is the end.
        harness.key_press(Key::ArrowRight);
        harness.run();
        assert_eq!(*harness.state(), 2);
        assert!(harness.get_by_label("Theme").is_focused());
    }
}
