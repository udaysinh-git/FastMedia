use egui::Ui;

use super::field::{CHOICE, face};
use super::{Menu, MenuEntry, Preview, Reply};
use crate::t;

/// Any number of a few choices, in a menu that stays open while the user ticks. The button says
/// how many are ticked.
#[must_use = "call show"]
pub struct TickList<'a> {
    name: &'a str,
    choices: &'a [&'a str],
    ticked: &'a [bool],
    width: f32,
    preview: Preview,
}

impl<'a> TickList<'a> {
    /// `ticked` goes with `choices`.
    pub fn new(name: &'a str, choices: &'a [&'a str], ticked: &'a [bool]) -> Self {
        Self {
            name,
            choices,
            ticked,
            width: CHOICE,
            preview: Preview::Live,
        }
    }

    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    #[doc(hidden)]
    pub fn preview(mut self, preview: Preview) -> Self {
        self.preview = preview;
        self
    }

    /// The value is the index of a choice that has to change.
    pub fn show(self, ui: &mut Ui) -> Reply<usize> {
        let is_on = |index: usize| self.ticked.get(index).copied().unwrap_or(false);
        let on = (0..self.choices.len())
            .filter(|index| is_on(*index))
            .count();
        let total = self.choices.len();
        let text = t!("kit-ticked", count = on, total = total);
        let response = face(ui, self.name, &text, self.width, self.preview);
        let entry =
            |(index, choice): (usize, &&str)| MenuEntry::item(index, *choice).checked(is_on(index));
        let entries: Vec<_> = self.choices.iter().enumerate().map(entry).collect();
        let menu = Menu::button(&response).name(self.name).stays_open();
        let value = menu.show(&entries).copied();
        Reply { response, value }
    }
}

#[cfg(test)]
mod tests {
    use egui::Key;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable as _;

    use super::*;
    use crate::theme::{Theme, install_bundled_fonts};

    #[test]
    fn the_menu_stays_while_ticking() {
        let mut harness = Harness::builder()
            .with_context_setup(|ctx| {
                install_bundled_fonts(ctx);
                Theme::default().apply(ctx);
            })
            .build_ui_state(
                |ui, ticked: &mut [bool; 3]| {
                    let choices = ["Folder", "Position", "Zoom"];
                    let list = TickList::new("In the title strip", &choices, &ticked[..]);
                    if let Some(index) = list.show(ui).value {
                        ticked[index] = !ticked[index];
                    }
                },
                [true; 3],
            );
        harness.run();
        let button = harness.get_by_label("In the title strip");
        assert_eq!(button.value().as_deref(), Some("3 of 3"));
        button.click();
        harness.run();
        harness.get_by_label("Folder").click();
        harness.run();
        harness.get_by_label("Zoom").click();
        harness.run();
        assert_eq!(*harness.state(), [false, true, false]);
        harness.key_press(Key::Escape);
        harness.run();
        assert!(harness.query_by_label("Zoom").is_none());
    }
}
