//! The name of a cell as a field.

use egui::text::{CCursor, CCursorRange};
use egui::text_edit::TextEditState;
use egui::{Area, EventFilter, Id, Key, Modifiers, Order, Rect, Ui, pos2};
use fm_core::ItemId;

use crate::t;
use crate::theme::{Theme, space};
use crate::widgets::TextField;

/// Points. A name in a small cell needs more room than the cell has.
const LEAST: f32 = 180.0;

/// A name that is being changed. Lives in [`GridState::rename`](super::GridState::rename).
#[derive(Clone, Debug, PartialEq)]
pub struct Rename {
    pub item: ItemId,
    pub text: String,
    /// Why the name was refused, below the field.
    pub error: Option<String>,
    /// Characters that are chosen at the start: the part before the dot.
    chosen: usize,
    begun: bool,
}

/// How the field was left.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RenameEvent {
    /// Enter, or Tab when `next` is true: then the next item gets the field.
    Keep {
        next: bool,
    },
    Drop,
}

impl Rename {
    pub fn new(item: ItemId, name: &str, is_folder: bool) -> Self {
        let dot = name.rfind('.').filter(|dot| *dot > 0 && !is_folder);
        let stem = &name[..dot.unwrap_or(name.len())];
        Self {
            item,
            text: name.to_owned(),
            error: None,
            chosen: stem.chars().count(),
            begun: false,
        }
    }

    /// The field again, with the name that was refused.
    pub fn refused(mut self, error: String) -> Self {
        self.error = Some(error);
        self.begun = false;
        self
    }

    /// `place` is the line of the name, which may be cut off by the end of the grid at `area`.
    pub(super) fn show(&mut self, ui: &Ui, area: Rect, place: Rect) -> Option<RenameEvent> {
        let ctx = ui.ctx();
        let id = Id::unique("fm-ui rename").with(self.item);
        // The line would take them for itself.
        let (enter, tab, escape) = if ctx.memory(|memory| memory.has_focus(id)) {
            ctx.input_mut(|input| {
                (
                    input.consume_key(Modifiers::NONE, Key::Enter),
                    input.consume_key(Modifiers::NONE, Key::Tab),
                    input.consume_key(Modifiers::NONE, Key::Escape),
                )
            })
        } else {
            (false, false, false)
        };
        if !std::mem::replace(&mut self.begun, true) {
            let mut state = TextEditState::load(ctx, id).unwrap_or_default();
            let chosen = CCursorRange::two(CCursor::new(0), CCursor::new(self.chosen));
            state.cursor.set_char_range(Some(chosen));
            state.store(ctx, id);
            ctx.memory_mut(|memory| memory.request_focus(id));
        }

        let width = place.width().max(LEAST).min(area.width() - space::S8);
        let height = Theme::of(ctx).control_height();
        let most = (area.right() - width - space::S4).max(area.left());
        let left = (place.center().x - width / 2.0).clamp(area.left(), most);
        let at = pos2(left, place.center().y - height / 2.0);
        let shown = Area::new(id.with("area"))
            .order(Order::Middle)
            .fixed_pos(at)
            .constrain(false)
            .show(ctx, |ui| {
                ui.set_clip_rect(area);
                ui.set_width(width);
                let name = t!("cmd-files-rename");
                TextField::new(id, &name, &mut self.text)
                    .without_label()
                    .error(self.error.as_deref())
                    .show(ui)
            });
        let response = shown.inner;
        // Tab goes to the next name and Esc leaves the name as it was.
        let filter = EventFilter {
            tab: true,
            horizontal_arrows: true,
            vertical_arrows: true,
            escape: true,
        };
        ctx.memory_mut(|memory| memory.set_focus_lock_filter(id, filter));
        if response.changed() {
            self.error = None;
        }
        if escape {
            return Some(RenameEvent::Drop);
        }
        if enter || tab {
            return Some(RenameEvent::Keep { next: tab });
        }
        if response.lost_focus() {
            // A click somewhere else. A refused name does not hold the user.
            return Some(match self.error {
                Some(_) => RenameEvent::Drop,
                None => RenameEvent::Keep { next: false },
            });
        }
        if !response.has_focus() {
            // The cell was off screen for a moment.
            response.request_focus();
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use egui_kittest::Harness;
    use fm_core::SetId;

    use super::*;
    use crate::theme::install_bundled_fonts;

    struct Page {
        rename: Rename,
        events: Vec<RenameEvent>,
    }

    fn harness(name: &str, is_folder: bool) -> Harness<'static, Page> {
        let item = ItemId {
            set: SetId(1),
            slot: 0,
        };
        let page = Page {
            rename: Rename::new(item, name, is_folder),
            events: Vec::new(),
        };
        let mut harness = Harness::builder()
            .with_size([400.0, 300.0])
            .with_context_setup(|ctx| {
                install_bundled_fonts(ctx);
                Theme::default().apply(ctx);
            })
            .build_ui_state(
                |ui, page: &mut Page| {
                    let area = ui.max_rect();
                    let place = Rect::from_center_size(area.center(), egui::vec2(96.0, 16.0));
                    let event = page.rename.show(ui, area, place);
                    page.events.extend(event);
                },
                page,
            );
        harness.run();
        harness
    }

    #[test]
    fn typing_replaces_the_part_before_the_dot() {
        for (name, is_folder, wanted) in [
            ("a.b.jpg", false, "new.jpg"),
            (".hidden", false, "new"),
            ("v1.2", true, "new"),
        ] {
            let mut harness = harness(name, is_folder);
            harness.event(egui::Event::Text("new".into()));
            harness.run();
            assert_eq!(harness.state().rename.text, wanted);
        }
    }

    #[test]
    fn enter_and_tab_keep_the_name_and_esc_drops_it() {
        for (key, wanted) in [
            (Key::Enter, RenameEvent::Keep { next: false }),
            (Key::Tab, RenameEvent::Keep { next: true }),
            (Key::Escape, RenameEvent::Drop),
        ] {
            let mut harness = harness("a.jpg", false);
            harness.key_press(key);
            harness.run();
            assert_eq!(harness.state().events, [wanted]);
        }
    }
}
