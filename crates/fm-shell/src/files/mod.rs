//! Copying, moving, renaming and deleting as the user sees it: questions, progress and results.
//!
//! A command sends its work with [`send`]. The engine answers with events, and only the window that
//! has asked gets them. A dialog is drawn without changing the window, so its state is in a cell, as
//! in `places`.

mod batch_rename;
pub(crate) mod confirm;
mod conflict;
pub(crate) mod done;
pub(crate) mod progress;
mod properties;
mod targets;

use fm_engine::{Command, Engine, Event, FileOp, OpId};

use crate::screen::{ScreenCx, ScreenOut};
use crate::state::WindowState;

/// The part of a window: its operations and its dialogs.
#[derive(Default)]
pub struct WindowFiles {
    /// Sent by this window and not at the end.
    ops: Vec<OpId>,
    #[allow(dead_code, reason = "each part fills its own state")]
    parts: Parts,
}

#[derive(Default)]
#[allow(dead_code, reason = "each part fills its own state")]
struct Parts {
    confirm: confirm::State,
    conflict: conflict::State,
    done: done::State,
    progress: progress::State,
    targets: targets::State,
}

impl WindowFiles {
    /// Whether a dialog waits for an answer. It gets every key.
    pub(crate) fn asks(&self) -> bool {
        self.parts.confirm.is_open()
    }
}

/// Starts an operation for this window.
pub(crate) fn send(window: &mut WindowState, engine: &Engine, op: FileOp) -> OpId {
    let id = engine.send(Command::File(op));
    window.files.ops.push(id);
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
    if !window.files.ops.contains(op) {
        return;
    }
    match event {
        Event::FileProgress { op, progress } => progress::changed(window, *op, progress),
        Event::FileConflict { op, conflict } => conflict::asked(window, engine, *op, conflict),
        Event::FilesDone { op, report } => {
            window.files.ops.retain(|open| open != op);
            progress::ended(window, *op);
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
}
