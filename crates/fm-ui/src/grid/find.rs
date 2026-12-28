//! Typed letters that jump to a name.

use egui::{Event, Ui};
use fm_core::{GridSource, ItemId, tune};

use super::GridState;

/// Seconds after which typed letters start a new name.
const TYPED_FOR: f64 = 1.0;

#[derive(Clone, Debug, Default)]
pub(super) struct Typed {
    text: String,
    at: f64,
}

impl GridState {
    /// Letters jump to the next name that begins with them.
    pub(super) fn type_name(
        &mut self,
        ui: &Ui,
        source: &dyn GridSource,
        focus: &mut Option<ItemId>,
    ) {
        if !tune::TYPE_TO_FIND.is_on() || ui.ctx().text_edit_focused() || ui.ctx().any_popup_open()
        {
            return;
        }
        let (typed, now) = ui.input(|input| {
            let texts = input.events.iter().filter_map(|event| match event {
                Event::Text(text) => Some(text.as_str()),
                _ => None,
            });
            (texts.collect::<String>(), input.time)
        });
        if typed.is_empty() {
            return;
        }
        if now - self.typed.at > TYPED_FOR {
            self.typed.text.clear();
        }
        // No name begins with a space.
        if self.typed.text.is_empty() && typed.trim().is_empty() {
            return;
        }
        self.typed.at = now;
        self.typed.text.push_str(&typed.to_lowercase());
        let len = source.len();
        let at = focus.and_then(|item| source.index_of(item)).unwrap_or(0);
        // The first letter goes on to another item, the next ones may stay.
        let skip = usize::from(focus.is_some() && self.typed.text.chars().count() == 1);
        let mut indices = (0..len).map(|step| (at + skip + step) % len);
        let begins = |index: &usize| {
            let row = source.item_at(*index).and_then(|item| source.row(item));
            row.is_some_and(|row| {
                let mut name = row.name.chars().flat_map(char::to_lowercase);
                self.typed.text.chars().all(|c| name.next() == Some(c))
            })
        };
        if let Some(index) = indices.find(begins)
            && let Some(item) = source.item_at(index)
        {
            self.selection.only(item);
            *focus = Some(item);
            self.reveal(index);
        }
    }
}
