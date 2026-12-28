use egui::{
    CornerRadius, EventFilter, Key, Rect, Role, Sense, Stroke, StrokeKind, Ui, WidgetInfo, pos2,
    vec2,
};

use super::{Preview, Reply, accent, presses, shows_focus, state, tooltip};
use crate::theme::{ControlKind, ControlState, RING, TextStyle, Theme, radius, space, surface};

/// One row of a [`SectionList`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Section<'a> {
    pub title: &'a str,
    /// How many results a search has in it. None without a search.
    pub hits: Option<usize>,
}

/// The sections of a page at its left. One of them is chosen, and Up and Down change it.
#[must_use = "call show"]
pub struct SectionList<'a> {
    name: &'a str,
    sections: &'a [Section<'a>],
    chosen: usize,
    preview: Preview,
}

impl<'a> Section<'a> {
    pub fn new(title: &'a str) -> Self {
        Self { title, hits: None }
    }

    pub fn hits(mut self, hits: usize) -> Self {
        self.hits = Some(hits);
        self
    }
}

impl<'a> SectionList<'a> {
    pub fn new(name: &'a str, sections: &'a [Section<'a>], chosen: usize) -> Self {
        Self {
            name,
            sections,
            chosen,
            preview: Preview::Live,
        }
    }

    /// Hover and press show on the row below the chosen one.
    #[doc(hidden)]
    pub fn preview(mut self, preview: Preview) -> Self {
        self.preview = preview;
        self
    }

    /// As wide as the space there is. The value is the index of another section, once.
    pub fn show(self, ui: &mut Ui) -> Reply<usize> {
        let theme = Theme::of(ui.ctx());
        let color = theme.on(surface(ui));
        let row = theme.row_height();
        let size = vec2(ui.available_width(), row * self.sections.len() as f32);
        let (rect, response) = ui.allocate_exact_size(size, Sense::focusable_noninteractive());
        let mut chosen = self.chosen;
        if response.has_focus() {
            ui.memory_mut(|memory| {
                let filter = EventFilter {
                    vertical_arrows: true,
                    ..Default::default()
                };
                memory.set_focus_lock_filter(response.id, filter);
            });
            let last = self.sections.len().saturating_sub(1);
            chosen = (chosen + presses(ui, Key::ArrowDown)).min(last);
            chosen = chosen.saturating_sub(presses(ui, Key::ArrowUp));
            if presses(ui, Key::Home) > 0 {
                chosen = 0;
            }
            if presses(ui, Key::End) > 0 {
                chosen = last;
            }
        }
        let place = |index: usize| {
            let top = rect.top() + row * index as f32;
            Rect::from_min_size(pos2(rect.left(), top), vec2(rect.width(), row))
        };
        let parts: Vec<_> = (0..self.sections.len())
            .map(|index| ui.interact(place(index), response.id.with(index), Sense::CLICK))
            .collect();
        if let Some(index) = parts.iter().position(egui::Response::clicked) {
            chosen = index;
        }
        for (index, (section, part)) in self.sections.iter().zip(&parts).enumerate() {
            let is_chosen = index == chosen;
            part.widget_info(|| {
                let enabled = ui.is_enabled();
                WidgetInfo::selected(Role::ListBoxOption, enabled, is_chosen, section.title)
            });
            let preview = if index == chosen + 1 {
                self.preview
            } else {
                Preview::Live
            };
            let state = if is_chosen {
                ControlState::Pressed
            } else {
                state(part, preview)
            };
            let look = theme.control(surface(ui), ControlKind::Quiet, state);
            let ink = if section.hits == Some(0) && state == ControlState::Rest {
                color.text_muted
            } else {
                look.text
            };
            let at = place(index);
            let painter = ui.painter();
            painter.rect(
                at,
                radius::CONTROL,
                look.fill,
                look.border,
                StrokeKind::Inside,
            );
            let mut right = at.right() - space::S8;
            if let Some(hits) = section.hits.filter(|hits| *hits > 0) {
                let count = hits.to_string();
                let job = TextStyle::Figure.line(count, color.text_secondary, row);
                let galley = painter.layout_job(job);
                right -= galley.size().x;
                let top = at.center().y - galley.size().y / 2.0;
                painter.galley(pos2(right, top), galley, color.text_secondary);
                right -= space::S8;
            }
            let style = if is_chosen {
                TextStyle::BodyStrong
            } else {
                TextStyle::Body
            };
            let left = at.left() + space::S8;
            let galley = painter.layout_job(style.line(section.title, ink, right - left));
            let cut = galley.elided;
            let top = at.center().y - galley.size().y / 2.0;
            painter.galley(pos2(left, top), galley, ink);
            if cut {
                tooltip(part, section.title, None);
            }
        }
        if shows_focus(&response, self.preview) && chosen < self.sections.len() {
            // Inside, since the next row begins at the edge.
            let ring = Stroke::new(RING, accent(ui));
            let corners = CornerRadius::from(radius::CONTROL);
            ui.painter()
                .rect_stroke(place(chosen), corners, ring, StrokeKind::Inside);
        }
        if chosen != self.chosen {
            ui.scroll_to_rect(place(chosen), None);
        }
        response.widget_info(|| {
            let mut info = WidgetInfo::labeled(Role::ListBox, ui.is_enabled(), self.name);
            let title = self.sections.get(chosen).map(|one| one.title.to_owned());
            info.current_text_value = title;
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
    fn a_click_and_the_arrows_choose_a_section() {
        let mut harness = Harness::builder()
            .with_context_setup(|ctx| {
                install_bundled_fonts(ctx);
                Theme::default().apply(ctx);
            })
            .build_ui_state(
                |ui, chosen: &mut usize| {
                    let sections = ["General", "Browser", "Viewer"].map(Section::new);
                    let list = SectionList::new("Sections", &sections, *chosen);
                    *chosen = list.show(ui).value.unwrap_or(*chosen);
                },
                0,
            );
        harness.get_by_label("Browser").click();
        harness.run();
        assert_eq!(*harness.state(), 1);
        for (key, wanted) in [
            (Key::Tab, 1),
            (Key::ArrowDown, 2),
            (Key::ArrowDown, 2),
            (Key::Home, 0),
            (Key::End, 2),
            (Key::ArrowUp, 1),
        ] {
            harness.key_press(key);
            harness.run();
            assert_eq!(*harness.state(), wanted, "{key:?}");
        }
        assert!(harness.get_by_label("Sections").is_focused());
    }
}
