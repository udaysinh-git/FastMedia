//! The dialog that makes links to files on a server, and ends them.

use std::cell::RefCell;
use std::sync::mpsc::{Receiver, channel};

use egui::Id;
use fm_core::{Location, VPath, VfsError};
use fm_engine::{NewShare, Servers, Share};
use fm_ui::t;
use fm_ui::theme::{ControlKind, TextRole, TextStyle};
use fm_ui::widgets::{
    Button, Dialog, DialogButton, NameLabel, Notice, Select, Text, TextField, check,
};

use super::done::name_of;
use crate::commands::Command;
use crate::places::{explain, wake};
use crate::redraw::Dirty;
use crate::screen::{ScreenCx, ScreenOut};
use crate::startup::spawn;
use crate::state::WindowState;

/// The argument of `files.share` with which the dialog hands over a link for the clipboard.
pub(crate) const COPY: &str = "copy";
/// Links on screen at once.
const MOST: usize = 8;
/// In the order of the list, in minutes.
const TIMES: [Option<u64>; 5] = [Some(60), Some(1440), Some(7 * 1440), Some(30 * 1440), None];

#[derive(Default)]
pub(super) struct State {
    open: RefCell<Option<Open>>,
    /// For the clipboard.
    link: RefCell<Option<String>>,
}

struct Open {
    items: Vec<(Location, bool)>,
    password: String,
    time: usize,
    may_write: bool,
    made: Option<Share>,
    error: Option<String>,
    links: Vec<Share>,
    work: Option<Receiver<Answer>>,
}

enum Answer {
    Made(Result<Share, VfsError>),
    Links(Result<Vec<Share>, VfsError>),
    Ended(Result<(), VfsError>),
}

impl State {
    pub(super) fn is_open(&self) -> bool {
        self.open.borrow().is_some()
    }
}

/// Files of one folder, or a single folder, each with whether it is one.
pub(crate) fn ask(window: &mut WindowState, servers: Servers, items: Vec<(Location, bool)>) {
    let mut open = Open {
        items,
        password: String::new(),
        time: 1,
        may_write: false,
        made: None,
        error: None,
        links: Vec::new(),
        work: None,
    };
    open.list(servers);
    *window.files.parts.share.open.get_mut() = Some(open);
    window.dirty = Dirty::all();
}

pub(crate) fn link(window: &mut WindowState) -> Option<String> {
    window.files.parts.share.link.get_mut().take()
}

impl Open {
    fn start(&mut self, run: impl FnOnce() -> Answer + Send + 'static) {
        let (answer, inbox) = channel();
        let started = spawn("share", move || {
            // Nobody listens any more when the dialog was closed.
            let _ = answer.send(run());
            wake();
        });
        match started {
            Ok(_) => self.work = Some(inbox),
            Err(error) => tracing::error!(%error, "cannot work on a link"),
        }
    }

    fn list(&mut self, servers: Servers) {
        if let Some((at, _)) = self.items.first().cloned() {
            self.start(move || Answer::Links(servers.shares(&at)));
        }
    }

    fn make(&mut self, servers: Servers) {
        let Some((at, _)) = self.items.first().cloned() else {
            return;
        };
        let all = self.items.iter();
        let items: Vec<(VPath, bool)> = all
            .map(|(item, is_folder)| (item.path.clone(), *is_folder))
            .collect();
        let (password, minutes) = (self.password.clone(), TIMES[self.time]);
        let may_write = self.may_write && self.is_folder();
        self.error = None;
        self.start(move || {
            let new = NewShare {
                items: &items,
                password: &password,
                minutes,
                may_write,
            };
            Answer::Made(servers.share(&at, &new))
        });
    }

    fn is_folder(&self) -> bool {
        matches!(&self.items[..], [(_, true)])
    }

    fn look(&mut self, servers: Servers, state: &State, out: &mut ScreenOut) {
        let answer = self.work.as_ref().and_then(|work| work.try_recv().ok());
        let Some(answer) = answer else {
            return;
        };
        self.work = None;
        let error = match answer {
            Answer::Made(Ok(share)) => {
                copy(&share, state, out);
                self.made = Some(share);
                self.list(servers);
                return;
            }
            Answer::Links(Ok(links)) => {
                self.links = links;
                return;
            }
            Answer::Ended(Ok(())) => {
                self.list(servers);
                return;
            }
            Answer::Made(Err(error)) | Answer::Links(Err(error)) | Answer::Ended(Err(error)) => {
                error
            }
        };
        tracing::info!(%error, "a link was refused");
        self.error = Some(explain(&error));
    }
}

fn copy(share: &Share, state: &State, out: &mut ScreenOut) {
    state.link.replace(share.url.clone());
    out.commands.push(Command {
        arg: Some(COPY.into()),
        ..Command::new("files.share")
    });
}

fn time_left(minutes: Option<u64>) -> String {
    match minutes {
        None => t!("share-always"),
        Some(0) => t!("share-over"),
        Some(left) if left <= 120 => t!("share-left-minutes", count = left),
        Some(left) if left <= 2880 => t!("share-left-hours", count = left / 60),
        Some(left) => t!("share-left-days", count = left / 1440),
    }
}

pub(super) fn show(ui: &mut egui::Ui, cx: &ScreenCx<'_>, out: &mut ScreenOut) {
    let state = &cx.window.files.parts.share;
    let mut all = state.open.borrow_mut();
    let Some(open) = &mut *all else {
        return;
    };
    open.look(cx.engine.servers(), state, out);
    let name = open.items.first().map(|(item, _)| name_of(item));
    let title = t!(
        "share-title",
        count = open.items.len(),
        name = name.unwrap_or_default()
    );
    let is_idle = open.work.is_none();
    let (close, make) = (t!("share-close"), t!("share-make"));
    let again = t!("share-copy");
    let is_made = open.made.is_some();
    let buttons = [
        DialogButton::new(&close, ControlKind::Plain),
        DialogButton::new(if is_made { &again } else { &make }, ControlKind::Primary)
            .enabled(is_made || is_idle),
    ];
    let id = Id::unique("files share");
    let window = Dialog::new(id, &title, &buttons, 0).form().focus(1);
    let mut end = None;
    let pressed = window.show(ui.ctx(), |ui| {
        if let Some(url) = open.made.as_ref().and_then(|made| made.url.as_deref()) {
            ui.add(Text::new(t!("share-copied")).style(TextStyle::BodyStrong));
            ui.add(NameLabel::new(url).role(TextRole::Secondary));
        } else {
            ui.add(Text::new(t!("share-text")).role(TextRole::Secondary).wrap());
            let names = [
                t!("share-hour"),
                t!("share-day"),
                t!("share-week"),
                t!("share-month"),
                t!("share-always"),
            ];
            let names = names.each_ref().map(String::as_str);
            let label = t!("share-for");
            if let Some(time) = Select::new(&label, &names, open.time).show(ui) {
                open.time = time;
            }
            let label = t!("share-password");
            TextField::new(id.with("password"), &label, &mut open.password)
                .password()
                .show(ui);
            if open.is_folder() {
                check(ui, &mut open.may_write, &t!("share-write"));
            }
        }
        if let Some(error) = &open.error {
            ui.add(Text::new(error).wrap());
        }
        if open.links.is_empty() {
            return;
        }
        ui.add(Text::new(t!("share-yours")).style(TextStyle::BodyStrong));
        for link in open.links.iter().rev().take(MOST) {
            ui.push_id(&link.key, |ui| {
                ui.horizontal(|ui| {
                    if ui.add(Button::new(&t!("share-end"))).clicked() && is_idle {
                        end = Some(link.key.clone());
                    }
                    let mut about = time_left(link.minutes);
                    if link.has_password {
                        about = format!("{about}. {}", t!("share-has-password"));
                    }
                    ui.add(Text::new(about).role(TextRole::Secondary));
                    ui.add(NameLabel::new(&link.what));
                });
            });
        }
    });
    if let Some(key) = end
        && let Some((at, _)) = open.items.first().cloned()
    {
        if open.made.as_ref().is_some_and(|made| made.key == key) {
            open.made = None;
        }
        let servers = cx.engine.servers();
        open.start(move || Answer::Ended(servers.unshare(&at, &key)));
        ui.ctx().request_repaint();
    }
    match pressed {
        Some(0) => {
            *all = None;
            ui.ctx().request_repaint();
        }
        Some(_) => {
            match &open.made {
                Some(made) => copy(made, state, out),
                None => open.make(cx.engine.servers()),
            }
            ui.ctx().request_repaint();
        }
        None => {}
    }
}

/// What the user hears when the link is on the clipboard.
pub(crate) fn copied() -> Notice {
    Notice::new(t!("share-copied"))
}
