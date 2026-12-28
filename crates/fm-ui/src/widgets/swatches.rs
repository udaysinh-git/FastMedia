use egui::{Color32, Key, Rect, Role, Sense, Stroke, StrokeKind, Ui, Vec2, WidgetInfo, pos2, vec2};

use super::{Preview, Reply, accent, focus_ring, presses, shows_focus, state, tooltip};
use crate::theme::{ControlState, RING, TextStyle, Theme, size, space, surface};

/// A colour with its name.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Swatch<'a> {
    pub color: Color32,
    pub name: &'a str,
}

/// A few colours in a row. The name of the chosen one stands at the left, so the choice does not
/// rest on colour. Left and Right change it.
#[must_use = "call show"]
pub struct Swatches<'a> {
    name: &'a str,
    swatches: &'a [Swatch<'a>],
    chosen: usize,
    preview: Preview,
}

const SIDE: f32 = 24.0;
/// The outline of the chosen one stands this far outside.
const OUTLINE: f32 = 2.0 * RING;

impl<'a> Swatches<'a> {
    pub fn new(name: &'a str, swatches: &'a [Swatch<'a>], chosen: usize) -> Self {
        Self {
            name,
            swatches,
            chosen,
            preview: Preview::Live,
        }
    }

    /// Hover and press show on the last colour.
    #[doc(hidden)]
    pub fn preview(mut self, preview: Preview) -> Self {
        self.preview = preview;
        self
    }

    /// The value is the index of another colour, once.
    pub fn show(self, ui: &mut Ui) -> Reply<usize> {
        let theme = Theme::of(ui.ctx());
        let color = theme.on(surface(ui));
        let style = TextStyle::Body;
        let ink = color.text_secondary;
        let cell = if theme.size(SIDE) > SIDE {
            size::TOUCH
        } else {
            SIDE + space::S8
        };
        let squares = self.swatches.len() as f32 * cell - (cell - SIDE) + 2.0 * OUTLINE;
        let room = (ui.available_width() - squares - space::S8).max(0.0);
        let painter = ui.painter().clone();
        let galley = |text: &str| painter.layout_job(style.line(text, ink, room));
        // Room for the longest name, so the squares stay where they are.
        let widths = self
            .swatches
            .iter()
            .map(|swatch| galley(swatch.name).size().x);
        let names = widths.fold(0.0, f32::max).ceil();
        let size = vec2(names + space::S8 + squares, theme.control_height());
        let (rect, response) = ui.allocate_exact_size(size, Sense::focusable_noninteractive());

        let mut chosen = self.chosen;
        if response.has_focus() {
            ui.memory_mut(|memory| {
                let filter = egui::EventFilter {
                    horizontal_arrows: true,
                    ..Default::default()
                };
                memory.set_focus_lock_filter(response.id, filter);
            });
            let last = self.swatches.len().saturating_sub(1);
            chosen = (chosen + presses(ui, Key::ArrowRight)).min(last);
            chosen = chosen.saturating_sub(presses(ui, Key::ArrowLeft));
        }
        let first = rect.right() - squares + OUTLINE + SIDE / 2.0;
        let mut parts = Vec::with_capacity(self.swatches.len());
        for index in 0..self.swatches.len() {
            let center = pos2(first + index as f32 * cell, rect.center().y);
            let target = Rect::from_center_size(center, vec2(cell, rect.height()));
            let shown = ui.interact(target, response.id.with(index), Sense::CLICK);
            if shown.clicked() {
                chosen = index;
            }
            parts.push((center, shown));
        }

        for (index, (swatch, (center, shown))) in self.swatches.iter().zip(&parts).enumerate() {
            let is_chosen = index == chosen;
            shown.widget_info(|| {
                WidgetInfo::selected(Role::RadioButton, ui.is_enabled(), is_chosen, swatch.name)
            });
            let preview = if index + 1 == parts.len() {
                self.preview
            } else {
                Preview::Live
            };
            let border = match state(shown, preview) {
                ControlState::Rest => color.line_strong,
                ControlState::Hover => color.text,
                ControlState::Pressed => color.text_secondary,
            };
            let square = Rect::from_center_size(*center, Vec2::splat(SIDE));
            let border = Stroke::new(theme.line_width(), border);
            let painter = ui.painter();
            painter.rect(square, 0.0, swatch.color, border, StrokeKind::Inside);
            if is_chosen {
                let outline = Stroke::new(RING, color.text);
                painter.rect_stroke(square.expand(RING), 0.0, outline, StrokeKind::Outside);
            }
            if self.preview == Preview::Live {
                tooltip(shown, swatch.name, None);
            }
        }
        let text = self.swatches.get(chosen).map_or("", |swatch| swatch.name);
        let shown = galley(text);
        let right = rect.right() - squares - space::S8;
        let at = pos2(
            right - shown.size().x,
            rect.center().y - shown.size().y / 2.0,
        );
        ui.painter().galley(at, shown, ink);
        if shows_focus(&response, self.preview) {
            let height = SIDE + 2.0 * OUTLINE;
            let center = pos2(rect.right() - squares / 2.0, rect.center().y);
            let around = Rect::from_center_size(center, vec2(squares, height));
            focus_ring(ui, around, accent(ui));
        }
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
    fn a_click_and_the_arrows_choose_a_colour() {
        let mut harness = Harness::builder()
            .with_context_setup(|ctx| {
                install_bundled_fonts(ctx);
                Theme::default().apply(ctx);
            })
            .build_ui_state(
                |ui, chosen: &mut usize| {
                    let swatches =
                        [("Yellow", 200), ("Blue", 100), ("Grey", 50)].map(|(name, level)| {
                            Swatch {
                                color: Color32::from_gray(level),
                                name,
                            }
                        });
                    let swatches = Swatches::new("Accent", &swatches, *chosen);
                    *chosen = swatches.show(ui).value.unwrap_or(*chosen);
                },
                0,
            );
        harness.get_by_label("Grey").click();
        harness.run();
        assert_eq!(*harness.state(), 2);
        harness.key_press(Key::Tab);
        harness.run();
        harness.key_press(Key::ArrowLeft);
        harness.run();
        assert_eq!(*harness.state(), 1);
        let group = harness.get_by_label("Accent");
        assert_eq!(group.value().as_deref(), Some("Blue"));
    }
}
