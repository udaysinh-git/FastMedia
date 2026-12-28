//! The list of folders behind copying and moving with a digit.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use egui::{Id, Key, Modifiers, Ui};
use fm_core::Location;
use fm_engine::Transfer;
use fm_ui::t;
use fm_ui::theme::{ControlKind, TextRole};
use fm_ui::widgets::{Button, Dialog, DialogButton, NameLabel, Text};
use rfd::AsyncFileDialog;

use crate::commands::Command;
use crate::keep;
use crate::places::wake;
use crate::redraw::Dirty;
use crate::screen::{ScreenCx, ScreenOut};
use crate::startup::spawn;
use crate::state::WindowState;

const DIGITS: [Key; 9] = [
    Key::Num1,
    Key::Num2,
    Key::Num3,
    Key::Num4,
    Key::Num5,
    Key::Num6,
    Key::Num7,
    Key::Num8,
    Key::Num9,
];
/// While the dialog of the system is open.
const LOOK_AGAIN: Duration = Duration::from_millis(100);

#[derive(Default)]
pub(super) struct State {
    open: RefCell<Option<Question>>,
    /// The user looks for another folder in the dialog of the system.
    asks: RefCell<Option<Asked>>,
}

#[derive(Clone)]
struct Question {
    how: Transfer,
    items: Vec<Location>,
    /// The first ones are from the settings, the others are recent.
    folders: Vec<PathBuf>,
    fixed: usize,
}

struct Asked {
    question: Question,
    /// `Some(None)` when the user has closed it.
    answer: Arc<Mutex<Option<Option<PathBuf>>>>,
}

impl State {
    pub(super) fn is_open(&self) -> bool {
        self.open.borrow().is_some()
    }
}

/// The folders behind the digits and how many of them are from the settings.
fn folders(window: &WindowState) -> (Vec<PathBuf>, usize) {
    let mut folders: Vec<PathBuf> = Vec::new();
    let mut add = |list: &[String]| {
        for folder in list.iter().map(PathBuf::from) {
            if folders.len() < DIGITS.len() && !folders.contains(&folder) {
                folders.push(folder);
            }
        }
        folders.len()
    };
    let fixed = add(&window.settings.files.targets);
    add(&keep::read(|state| state.targets.0.clone()).unwrap_or_default());
    (folders, fixed)
}

/// The folder behind a digit from 1.
pub(crate) fn behind(window: &WindowState, digit: usize) -> Option<PathBuf> {
    folders(window).0.into_iter().nth(digit.checked_sub(1)?)
}

pub(crate) fn ask(window: &mut WindowState, how: Transfer, items: Vec<Location>) {
    let (folders, fixed) = folders(window);
    let question = Question {
        how,
        items,
        folders,
        fixed,
    };
    *window.files.parts.targets.open.get_mut() = Some(question);
    window.dirty = Dirty::all();
}

/// The files that the dialog was opened for. Only once.
pub(crate) fn asked_for(window: &mut WindowState) -> Option<Vec<Location>> {
    let state = &mut window.files.parts.targets;
    let question = state.open.get_mut().take()?;
    window.dirty = Dirty::all();
    Some(question.items)
}

/// The newest folder comes first.
pub(crate) fn remember(folder: &Path) {
    let Some(folder) = folder.to_str() else {
        return;
    };
    keep::change(|state| {
        let list = state.targets.0.get_or_insert_default();
        list.retain(|old| old != folder);
        list.insert(0, folder.to_owned());
        list.truncate(DIGITS.len());
    });
}

fn name(how: Transfer) -> &'static str {
    match how {
        Transfer::Copy => "files.copy_to",
        Transfer::Move => "files.move_to",
    }
}

fn go(out: &mut ScreenOut, how: Transfer, folder: &Path) {
    out.commands.push(Command {
        arg: Some(folder.to_string_lossy().into()),
        ..Command::new(name(how))
    });
}

pub(super) fn show(ui: &mut Ui, cx: &ScreenCx<'_>, out: &mut ScreenOut) {
    let state = &cx.window.files.parts.targets;
    answered(ui, state, out);
    let mut open = state.open.borrow_mut();
    let Some(question) = &*open else {
        return;
    };
    let title = match question.how {
        Transfer::Copy => t!("targets-copy"),
        Transfer::Move => t!("targets-move"),
    };
    let (cancel, other) = (t!("transfer-cancel"), t!("targets-other"));
    let kind = if question.folders.is_empty() {
        ControlKind::Primary
    } else {
        ControlKind::Plain
    };
    let buttons = [
        DialogButton::new(&cancel, ControlKind::Plain),
        DialogButton::new(&other, kind),
    ];
    let window = Dialog::new(Id::unique("files targets"), &title, &buttons, 0)
        .form()
        .focus(1);
    let mut chosen = None;
    let pressed = window.show(ui.ctx(), |ui| {
        for (index, folder) in question.folders.iter().enumerate() {
            if index == question.fixed {
                ui.add(Text::new(t!("targets-recent")).role(TextRole::Secondary));
            }
            if row(ui, index, folder) {
                chosen = Some(index);
            }
        }
    });
    // The key that has opened the dialog takes the newest folder. The viewer has letters for it.
    let again = match question.how {
        Transfer::Copy => [Key::F8, Key::C],
        Transfer::Move => [Key::F7, Key::M],
    };
    let mut hit = |key| ui.input_mut(|input| input.consume_key(Modifiers::NONE, key));
    if again.into_iter().any(&mut hit) {
        let newest = keep::read(|state| state.targets.0.as_ref()?.first().map(PathBuf::from));
        chosen = question
            .folders
            .iter()
            .position(|folder| Some(folder) == newest.as_ref());
    }
    let digit = DIGITS.into_iter().position(&mut hit);
    let folder = chosen
        .or(digit)
        .and_then(|index| question.folders.get(index));
    if let Some(folder) = folder {
        // The command closes the dialog.
        go(out, question.how, folder);
        return;
    }
    match pressed {
        None => return,
        Some(1) => {
            state.asks.replace(Some(Asked::new(question.clone())));
        }
        Some(_) => {}
    }
    *open = None;
    ui.ctx().request_repaint();
}

/// A digit, the name of the folder and where it is.
fn row(ui: &mut Ui, index: usize, folder: &Path) -> bool {
    let name = folder.file_name().unwrap_or(folder.as_os_str());
    let text = format!("{}  {}", index + 1, short(&name.to_string_lossy()));
    ui.horizontal(|ui| {
        let pressed = ui.add(Button::new(&text)).clicked();
        let place = folder.to_string_lossy();
        ui.add(NameLabel::new(&place).role(TextRole::Secondary));
        pressed
    })
    .inner
}

/// The whole name is in the path beside it.
fn short(name: &str) -> String {
    const MOST: usize = 24;
    if name.chars().count() <= MOST {
        return name.to_owned();
    }
    let start: String = name.chars().take(MOST - 1).collect();
    format!("{start}\u{2026}")
}

impl Asked {
    /// Shows the dialog of the system, which does not hold up this program.
    fn new(question: Question) -> Self {
        let mut dialog = AsyncFileDialog::new().set_title(match question.how {
            Transfer::Copy => t!("targets-copy"),
            Transfer::Move => t!("targets-move"),
        });
        if let Some(folder) = question.folders.first() {
            dialog = dialog.set_directory(folder);
        }
        let picked = dialog.pick_folder();
        let answer = Arc::new(Mutex::new(None));
        let to = Arc::clone(&answer);
        let set = |to: &Mutex<_>, folder| {
            *to.lock().unwrap_or_else(PoisonError::into_inner) = Some(folder);
        };
        let started = spawn("file dialog", move || {
            let folder = pollster::block_on(picked);
            set(&to, folder.map(|folder| folder.path().to_owned()));
            wake();
        });
        if let Err(error) = started {
            tracing::error!(%error, "cannot wait for the file dialog");
            set(&answer, None);
        }
        Self { question, answer }
    }
}

/// Looks whether the dialog of the system is done.
fn answered(ui: &Ui, state: &State, out: &mut ScreenOut) {
    let mut asks = state.asks.borrow_mut();
    let Some(asked) = &mut *asks else {
        return;
    };
    let answer = asked.answer.lock();
    let answer = answer.unwrap_or_else(PoisonError::into_inner).take();
    let Some(answer) = answer else {
        ui.ctx().request_repaint_after(LOOK_AGAIN);
        return;
    };
    if let Some(folder) = answer {
        go(out, asked.question.how, &folder);
        // The command takes the files from here.
        state.open.replace(Some(asked.question.clone()));
    }
    *asks = None;
}
