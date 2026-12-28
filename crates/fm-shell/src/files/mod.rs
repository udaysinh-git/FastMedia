//! Copying, moving, renaming and deleting as the user sees it: questions, progress and results.
//!
//! A command sends its work with [`send`]. The engine answers with events, and only the window that
//! has asked gets them. A dialog is drawn without changing the window, so its state is in a cell, as
//! in `places`.

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

mod batch_rename;
pub(crate) mod confirm;
mod conflict;
pub(crate) mod done;
pub(crate) mod handed;
pub(crate) mod leave;
pub(crate) mod progress;
mod properties;
pub(crate) mod share;
pub(crate) mod size;
pub(crate) mod targets;
pub(crate) mod unfinished;

use fm_core::{Location, PlaceId};
use fm_engine::{Command, Engine, Event, FileOp, FileReport, OpId};
use fm_platform::clipboard;
use fm_ui::t;

use crate::redraw::Dirty;
use crate::screen::{ScreenCx, ScreenOut};
use crate::startup::spawn;
use crate::state::WindowState;

/// What takes less is seen in the window.
const LONG: Duration = Duration::from_secs(10);

/// The part of a window: its operations and its dialogs.
#[derive(Default)]
pub struct WindowFiles {
    /// Sent by this window and not at the end.
    ops: Vec<Sent>,
    /// Another window is in front, so a message of the system says that a transfer has ended.
    pub(crate) is_behind: bool,
    parts: Parts,
}

struct Sent {
    id: OpId,
    /// With a server, so that it can stop and go on later.
    can_pause: bool,
    begun: Instant,
}

#[derive(Default)]
struct Parts {
    confirm: confirm::State,
    conflict: conflict::State,
    done: done::State,
    handed: handed::State,
    leave: leave::State,
    progress: progress::State,
    share: share::State,
    size: size::State,
    targets: targets::State,
}

impl WindowFiles {
    /// Whether a dialog waits for an answer. It gets every key.
    pub(crate) fn asks(&self) -> bool {
        let parts = &self.parts;
        parts.confirm.is_open()
            || parts.conflict.is_open()
            || parts.share.is_open()
            || parts.leave.is_open()
            || parts.targets.is_open()
    }

    /// The operation in the status bar, or else the last one that is not at its end.
    pub(crate) fn running(&self) -> Option<OpId> {
        let shown = self.parts.progress.shown();
        shown.or_else(|| self.ops.last().map(|sent| sent.id))
    }

    /// The same one, when it can go on later.
    pub(crate) fn pausable(&self) -> Option<OpId> {
        let id = self.running()?;
        let sent = self.ops.iter().find(|sent| sent.id == id)?;
        sent.can_pause.then_some(id)
    }
}

/// Files on servers that wait for a paste, and whether they were cut. The clipboard of the system
/// only knows files of this computer.
static FROM_SERVER: Mutex<(Vec<Location>, bool)> = Mutex::new((Vec::new(), false));

pub(crate) fn set_from_server(files: Vec<Location>, cut: bool) {
    *FROM_SERVER.lock().unwrap_or_else(PoisonError::into_inner) = (files, cut);
}

/// The same files without taking them away.
fn from_server_now() -> Vec<Location> {
    let all = FROM_SERVER.lock().unwrap_or_else(PoisonError::into_inner);
    all.0.clone()
}

/// Files that were cut can be pasted once.
pub(crate) fn from_server() -> (Vec<Location>, bool) {
    let mut all = FROM_SERVER.lock().unwrap_or_else(PoisonError::into_inner);
    if all.1 {
        std::mem::take(&mut *all)
    } else {
        all.clone()
    }
}

/// Files of all windows that wait to be moved by a paste.
static CUT: Mutex<Vec<Location>> = Mutex::new(Vec::new());

fn cut() -> MutexGuard<'static, Vec<Location>> {
    CUT.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Says which files are cut. An empty list is for a clipboard with something else.
pub(crate) fn set_cut(files: Vec<Location>) {
    *cut() = files;
}

/// Whether anything is cut at all, which is quicker to ask than [`is_cut`].
pub(crate) fn has_cut() -> bool {
    !cut().is_empty()
}

pub(crate) fn is_cut(file: &Location) -> bool {
    cut().contains(file)
}

/// Another program can have used the clipboard while its window was in front.
pub(crate) fn look_at_clipboard(window: &mut WindowState) {
    if !has_cut() {
        return;
    }
    let on_server = cut().iter().any(|file| file.place != PlaceId::LOCAL);
    let now = clipboard::take();
    let is_ours = if on_server {
        !matches!(now, Ok(Some(_)))
    } else {
        matches!(now, Ok(Some(files)) if files.cut)
    };
    if !is_ours {
        if on_server {
            set_from_server(Vec::new(), false);
        }
        set_cut(Vec::new());
        window.dirty |= Dirty::BROWSER;
    }
}

/// Starts an operation for this window.
pub(crate) fn send(window: &mut WindowState, engine: &Engine, op: FileOp) -> OpId {
    let can_pause = match &op {
        FileOp::Transfer { items, to, .. } => {
            to.place != PlaceId::LOCAL || items.iter().any(|item| item.place != PlaceId::LOCAL)
        }
        _ => false,
    };
    let id = engine.send(Command::File(op));
    window.files.ops.push(Sent {
        id,
        can_pause,
        begun: Instant::now(),
    });
    // The others go on after the next start.
    if !can_pause {
        leave::began(id);
    }
    id
}

/// One event of the engine. Every window gets every event.
pub(crate) fn event(window: &mut WindowState, event: &Event, engine: &Engine) {
    done::listed(window, engine, event);
    let (Event::FileProgress { op, .. }
    | Event::FileConflict { op, .. }
    | Event::FilesDone { op, .. }) = event
    else {
        return;
    };
    if let Event::FilesDone { op, .. } = event {
        leave::ended(window, *op);
    }
    if !window.files.ops.iter().any(|sent| sent.id == *op) {
        return;
    }
    match event {
        Event::FileProgress { op, progress } => progress::changed(window, *op, progress),
        Event::FileConflict { op, conflict } => conflict::asked(window, engine, *op, conflict),
        Event::FilesDone { op, report } => {
            let begun = window.files.ops.iter().find(|open| open.id == *op);
            let took = begun.map(|open| open.begun.elapsed());
            window.files.ops.retain(|open| open.id != *op);
            if took.is_some_and(|took| took >= LONG) {
                tell_behind(window, report);
            }
            if report.paused {
                unfinished::add(report.op.clone());
            }
            progress::ended(window, *op);
            conflict::ended(window, *op);
            handed::ended(window, *op, report);
            done::done(window, engine, report);
        }
        _ => {}
    }
}

/// Says it outside of the window, which the user does not look at.
fn tell_behind(window: &WindowState, report: &FileReport) {
    let is_wanted = window.settings.transfers.notify && window.files.is_behind;
    if !is_wanted || report.cancelled {
        return;
    }
    let count = match &report.op {
        FileOp::Transfer { .. } => report.created.len() + report.moved.len(),
        FileOp::KeepOffline { .. } | FileOp::HandOver { .. } => report.created.len(),
        _ => return,
    };
    let title = if report.failed.is_empty() {
        t!("transfer-ended")
    } else {
        t!("transfer-failed", count = report.failed.len())
    };
    let text = t!("transfer-ended-files", count = count);
    let told = spawn("notify", move || {
        if let Err(error) = fm_platform::notify(&title, &text) {
            tracing::info!(%error, "the system shows no message");
        }
    });
    if let Err(error) = told {
        tracing::warn!(%error, "the system shows no message");
    }
}

/// The open dialog, over the browser and the viewer.
pub(crate) fn show(ui: &mut egui::Ui, cx: &ScreenCx<'_>, out: &mut ScreenOut) {
    confirm::show(ui, cx, out);
    conflict::show(ui, cx, out);
    share::show(ui, cx, out);
    targets::show(ui, cx, out);
    leave::show(ui, cx, out);
}
