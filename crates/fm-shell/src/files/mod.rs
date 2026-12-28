//! Copying, moving, renaming and deleting as the user sees it: questions, progress and results.
//!
//! A command sends its work with [`send`]. The engine answers with events, and only the window that
//! has asked gets them. A dialog is drawn without changing the window, so its state is in a cell, as
//! in `places`.

use std::sync::{Mutex, MutexGuard, PoisonError};

mod batch_rename;
pub(crate) mod confirm;
mod conflict;
pub(crate) mod done;
pub(crate) mod leave;
pub(crate) mod progress;
mod properties;
pub(crate) mod targets;

use fm_core::Location;
use fm_engine::{Command, Engine, Event, FileOp, OpId};
use fm_platform::clipboard;

#[cfg(feature = "video")]
pub(crate) use conflict::texture;

use crate::redraw::Dirty;
use crate::screen::{ScreenCx, ScreenOut};
use crate::state::WindowState;

/// The part of a window: its operations and its dialogs.
#[derive(Default)]
pub struct WindowFiles {
    /// Sent by this window and not at the end.
    ops: Vec<OpId>,
    parts: Parts,
}

#[derive(Default)]
struct Parts {
    confirm: confirm::State,
    conflict: conflict::State,
    done: done::State,
    leave: leave::State,
    progress: progress::State,
    targets: targets::State,
}

impl WindowFiles {
    /// Whether a dialog waits for an answer. It gets every key.
    pub(crate) fn asks(&self) -> bool {
        let parts = &self.parts;
        parts.confirm.is_open()
            || parts.conflict.is_open()
            || parts.leave.is_open()
            || parts.targets.is_open()
    }

    /// The operation that this window has begun last, if it is not at its end.
    pub(crate) fn running(&self) -> Option<OpId> {
        self.ops.last().copied()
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
    if has_cut() && !matches!(clipboard::take(), Ok(Some(files)) if files.cut) {
        set_cut(Vec::new());
        window.dirty |= Dirty::BROWSER;
    }
}

/// Starts an operation for this window.
pub(crate) fn send(window: &mut WindowState, engine: &Engine, op: FileOp) -> OpId {
    let id = engine.send(Command::File(op));
    window.files.ops.push(id);
    leave::began(id);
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
    if !window.files.ops.contains(op) {
        return;
    }
    match event {
        Event::FileProgress { op, progress } => progress::changed(window, *op, progress),
        Event::FileConflict { op, conflict } => conflict::asked(window, engine, *op, conflict),
        Event::FilesDone { op, report } => {
            window.files.ops.retain(|open| open != op);
            progress::ended(window, *op);
            conflict::ended(window, *op);
            done::done(window, engine, report);
        }
        _ => {}
    }
}

/// The open dialog, over the browser and the viewer.
pub(crate) fn show(ui: &mut egui::Ui, cx: &ScreenCx<'_>, out: &mut ScreenOut) {
    confirm::show(ui, cx, out);
    conflict::show(ui, cx, out);
    targets::show(ui, cx, out);
    leave::show(ui, cx, out);
}
