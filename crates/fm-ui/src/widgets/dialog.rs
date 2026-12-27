use egui::{Align, Area, Context, Id, Key, LayerId, Modal, Modifiers, Order, Popup, Ui};

use super::{Button, Text, aligned_row};
use crate::theme::{ControlKind, TextStyle, Theme, size, space};

/// A button in the last row of a dialog.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DialogButton<'a> {
    pub text: &'a str,
    pub kind: ControlKind,
    pub enabled: bool,
}

impl<'a> DialogButton<'a> {
    pub fn new(text: &'a str, kind: ControlKind) -> Self {
        Self {
            text,
            kind,
            enabled: true,
        }
    }

    /// A button that is off does not answer.
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

/// A question that blocks the window until it is answered. One dialog of an id at a time.
#[must_use = "call show"]
pub struct Dialog<'a> {
    id: Id,
    title: &'a str,
    buttons: &'a [DialogButton<'a>],
    focus: Option<usize>,
    width: f32,
    cancel: usize,
    opacity: f32,
}

impl<'a> Dialog<'a> {
    /// `cancel` is the index of the button that Esc presses. It also has the focus at the start, so
    /// that Enter deletes nothing by accident.
    pub fn new(id: Id, title: &'a str, buttons: &'a [DialogButton<'a>], cancel: usize) -> Self {
        Self {
            id,
            title,
            buttons,
            focus: Some(cancel),
            width: size::MESSAGE,
            cancel,
            opacity: 1.0,
        }
    }

    /// Another button has the focus at the start, for a question without a risk.
    pub fn focus(mut self, button: usize) -> Self {
        self.focus = Some(button);
        self
    }

    /// For a dialog with fields. No button has the focus at the start, so the body gives it to a
    /// field.
    pub fn form(mut self) -> Self {
        self.focus = None;
        self.width = size::FORM;
        self
    }

    /// Below 1 while it fades out. Its buttons do nothing then.
    pub fn opacity(mut self, opacity: f32) -> Self {
        self.opacity = opacity;
        self
    }

    /// Returns the index of the button that was pressed. Show the dialog until then, and for 80 ms
    /// longer with a falling opacity.
    pub fn show(self, ctx: &Context, body: impl FnOnce(&mut Ui)) -> Option<usize> {
        let theme = Theme::of(ctx);
        let layer = LayerId::new(Order::Foreground, self.id);
        let opened = !ctx.memory(|memory| memory.areas().visible_last_frame(&layer));
        let leaving = self.opacity < 1.0;
        let area: Area = Modal::default_area(self.id).accessible_name(self.title);
        let modal = Modal::new(self.id)
            .area(area)
            .backdrop_color(theme.color.scrim.gamma_multiply(self.opacity))
            .frame(theme.raised(space::S24).multiply_with_opacity(self.opacity));
        let shown = modal.show(ctx, |ui| {
            ui.set_opacity(self.opacity);
            if leaving {
                ui.disable();
            }
            self.contents(ui, opened, body)
        });
        if leaving {
            return None;
        }
        let top = shown.is_top_modal && !Popup::is_any_open(ctx);
        if top && ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape)) {
            return Some(self.cancel);
        }
        shown.inner
    }

    fn contents(&self, ui: &mut Ui, opened: bool, body: impl FnOnce(&mut Ui)) -> Option<usize> {
        let window = ui.ctx().content_rect().width();
        ui.set_width(self.width.min(window - space::S32) - 2.0 * space::S24);
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.add(Text::new(self.title).style(TextStyle::Title).wrap());
        ui.add_space(space::S8);
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = space::S8;
            body(ui);
        });
        ui.add_space(space::S24);
        aligned_row(ui, Align::Max, |ui| {
            let mut pressed = None;
            for (index, button) in self.buttons.iter().enumerate() {
                let shown = Button::new(button.text).kind(button.kind);
                let shown = ui.add_enabled(button.enabled, shown);
                if opened && self.focus == Some(index) {
                    shown.request_focus();
                }
                if shown.clicked() {
                    pressed = Some(index);
                }
            }
            pressed
        })
    }
}

#[cfg(test)]
mod tests {
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable as _;

    use super::*;
    use crate::theme::install_bundled_fonts;

    #[derive(Default)]
    struct State {
        behind: u32,
        answer: Option<usize>,
        opacity: f32,
    }

    fn harness() -> Harness<'static, State> {
        let state = State {
            opacity: 1.0,
            ..Default::default()
        };
        let mut harness = Harness::builder()
            .with_context_setup(|ctx| {
                install_bundled_fonts(ctx);
                Theme::default().apply(ctx);
            })
            .build_ui_state(
                |ui, state: &mut State| {
                    if ui.add(Button::new("Behind")).clicked() {
                        state.behind += 1;
                    }
                    if state.answer.is_none() {
                        let buttons = [
                            DialogButton::new("Cancel", ControlKind::Plain),
                            DialogButton::new("Delete", ControlKind::Danger),
                        ];
                        state.answer = Dialog::new(Id::unique("delete"), "Delete?", &buttons, 0)
                            .opacity(state.opacity)
                            .show(ui.ctx(), |ui| {
                                ui.add(Text::new("It is not in a trash.").wrap());
                            });
                    }
                },
                state,
            );
        harness.run();
        harness
    }

    #[test]
    fn enter_answers_with_the_safe_button() {
        let mut harness = harness();
        assert!(harness.get_by_label("Cancel").is_focused());
        harness.key_press(Key::Enter);
        harness.run();
        assert_eq!(harness.state().answer, Some(0));
    }

    #[test]
    fn esc_cancels_and_a_click_answers() {
        let mut harness = harness();
        harness.key_press(Key::Escape);
        harness.run();
        assert_eq!(harness.state().answer, Some(0));
        harness.state_mut().answer = None;
        harness.run();
        harness.get_by_label("Delete").click();
        harness.run();
        assert_eq!(harness.state().answer, Some(1));
    }

    #[test]
    fn the_window_behind_is_out_of_reach() {
        let mut harness = harness();
        harness.get_by_label("Behind").click();
        harness.run();
        assert_eq!(harness.state().behind, 0);
        // Outside of the dialog a click is no answer.
        assert_eq!(harness.state().answer, None);
    }

    #[test]
    fn it_does_nothing_while_it_fades_out() {
        let mut harness = harness();
        harness.state_mut().opacity = 0.5;
        harness.run();
        harness.get_by_label("Delete").click();
        harness.key_press(Key::Escape);
        harness.run();
        assert_eq!(harness.state().answer, None);
    }
}
