//! Asks before files are deleted for good, and for the new name of the file in the viewer.
//!
//! The dialog sends a command with the argument [`AGREED`]. What the user has agreed to stays here
//! until then, so that no key and no script can skip the question.

use std::cell::RefCell;

use egui::{Id, Key};
use fm_core::{Location, PlaceId};
use fm_engine::{FileOp, is_valid_name};
use fm_ui::t;
use fm_ui::theme::{ControlKind, TextRole};
use fm_ui::widgets::{Dialog, DialogButton, Text, TextField};

use super::done::name_of;
use crate::commands::Command;
use crate::redraw::Dirty;
use crate::screen::{ScreenCx, ScreenOut};
use crate::state::WindowState;

pub(crate) const AGREED: &str = "agreed";

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Question {
    Trash(Vec<Location>),
    Delete {
        items: Vec<Location>,
        /// They were to go to the trash.
        no_trash: bool,
    },
    Rename {
        item: Location,
        text: String,
        error: Option<String>,
    },
}

#[derive(Default)]
pub(super) struct State {
    open: RefCell<Option<Question>>,
    agreed: RefCell<Option<FileOp>>,
}

impl State {
    pub(super) fn is_open(&self) -> bool {
        self.open.borrow().is_some()
    }
}

pub(crate) fn ask(window: &mut WindowState, question: Question) {
    let state = &mut window.files.parts.confirm;
    *state.open.get_mut() = Some(question);
    *state.agreed.get_mut() = None;
    window.dirty = Dirty::all();
}

/// What the user has agreed to. Only once.
pub(crate) fn agreed(window: &mut WindowState) -> Option<FileOp> {
    window.files.parts.confirm.agreed.get_mut().take()
}

pub(super) fn show(ui: &mut egui::Ui, cx: &ScreenCx<'_>, out: &mut ScreenOut) {
    let state = &cx.window.files.parts.confirm;
    let mut open = state.open.borrow_mut();
    let Some(question) = &mut *open else {
        return;
    };
    let (is_over, op) = match question {
        Question::Trash(items) => {
            let title = t!("trash-ask", count = items.len());
            let yes = t!("trash-move");
            let agreed = decide(ui, &title, &yes, ControlKind::Primary, items, None);
            let op = |items: &Vec<Location>| FileOp::Trash {
                items: items.clone(),
            };
            (
                agreed.is_some(),
                agreed.filter(|yes| *yes).map(|_| op(items)),
            )
        }
        Question::Delete { items, no_trash } => {
            let title = t!("trash-delete-ask", count = items.len());
            let yes = t!("trash-delete");
            let warning = if *no_trash {
                let on_server = items.iter().any(|item| item.place != PlaceId::LOCAL);
                let none = if on_server {
                    t!("trash-none-server")
                } else {
                    t!("trash-none")
                };
                format!("{none} {}", t!("trash-delete-text"))
            } else {
                t!("trash-delete-text")
            };
            let agreed = decide(ui, &title, &yes, ControlKind::Danger, items, Some(warning));
            let op = |items: &Vec<Location>| FileOp::Delete {
                items: items.clone(),
            };
            (
                agreed.is_some(),
                agreed.filter(|yes| *yes).map(|_| op(items)),
            )
        }
        Question::Rename { item, text, error } => match new_name(ui, text, error) {
            None => (false, None),
            Some(false) => (true, None),
            Some(true) if *text == name_of(item) => (true, None),
            Some(true) if !is_valid_name(text) => {
                *error = Some(t!("rename-wrong"));
                ui.ctx().request_repaint();
                (false, None)
            }
            Some(true) => {
                let (item, name) = (item.clone(), text.clone());
                (true, Some(FileOp::Rename { item, name }))
            }
        },
    };
    if !is_over {
        return;
    }
    *open = None;
    if let Some(op) = op {
        let command = match &op {
            FileOp::Trash { .. } => "files.trash",
            FileOp::Delete { .. } => "files.delete",
            _ => "files.rename",
        };
        state.agreed.replace(Some(op));
        out.commands.push(Command {
            arg: Some(AGREED.into()),
            ..Command::new(command)
        });
    }
    ui.ctx().request_repaint();
}

/// `Some(false)` is Cancel, which has the focus at the start.
fn decide(
    ui: &egui::Ui,
    title: &str,
    yes: &str,
    kind: ControlKind,
    items: &[Location],
    warning: Option<String>,
) -> Option<bool> {
    let cancel = t!("trash-cancel");
    let buttons = [
        DialogButton::new(&cancel, ControlKind::Plain),
        DialogButton::new(yes, kind),
    ];
    let window = Dialog::new(Id::unique("files confirm"), title, &buttons, 0);
    let pressed = window.show(ui.ctx(), |ui| {
        if let [item] = items {
            ui.add(Text::new(item.path.to_string_lossy()).wrap());
        }
        if let Some(warning) = warning {
            ui.add(Text::new(warning).role(TextRole::Secondary).wrap());
        }
    });
    pressed.map(|index| index == 1)
}

/// `Some(true)` when the name is to be kept.
fn new_name(ui: &egui::Ui, text: &mut String, error: &mut Option<String>) -> Option<bool> {
    let (title, keep, cancel) = (t!("rename-title"), t!("rename-keep"), t!("trash-cancel"));
    let buttons = [
        DialogButton::new(&cancel, ControlKind::Plain),
        DialogButton::new(&keep, ControlKind::Primary),
    ];
    let id = Id::unique("files rename");
    let mut entered = false;
    let window = Dialog::new(id, &title, &buttons, 0).form();
    let pressed = window.show(ui.ctx(), |ui| {
        let response = TextField::new(id.with("name"), &title, text)
            .without_label()
            .error(error.as_deref())
            .show(ui);
        if response.changed() {
            *error = None;
        }
        entered = response.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
        if entered || ui.memory(|memory| memory.focused().is_none()) {
            response.request_focus();
        }
    });
    pressed.map(|index| index == 1).or(entered.then_some(true))
}
