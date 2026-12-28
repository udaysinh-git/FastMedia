//! Copying, moving, renaming and deleting as the user sees it: questions, progress and results.
//!
//! A command sends its work with [`send`]. The engine answers with events, and only the window that
//! has asked gets them. A dialog is drawn without changing the window, so its state is in a cell, as
//! in `places`.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

mod batch_rename;
pub(crate) mod confirm;
mod conflict;
pub(crate) mod done;
pub(crate) mod history;
pub(crate) mod leave;
pub(crate) mod progress;
mod properties;
pub(crate) mod targets;

use fm_core::Location;
use fm_engine::{Command, Engine, Event, FileOp, OpId, Transfer};
use fm_platform::clipboard;

use crate::redraw::Dirty;
use crate::screen::{ScreenCx, ScreenOut};
use crate::state::WindowState;
#[cfg(feature = "video")]
use crate::viewer::queue;

/// The part of a window: its operations and its dialogs.
#[derive(Default)]
pub struct WindowFiles {
    /// Sent by this window and not at the end.
    ops: Vec<OpId>,
    /// What those operations take from its place.
    taken: Vec<(OpId, Vec<PathBuf>)>,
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

    /// Whether a file is about to go, or has gone and the folder still shows it. The player leaves
    /// it closed until then.
    #[cfg(feature = "video")]
    pub(crate) fn takes(&self, file: &Path) -> bool {
        let taken = self.taken.iter().flat_map(|(_, files)| files);
        is_in(file, taken) || self.parts.done.has_gone(file)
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

/// Whether it is one of `files` or in a folder among them.
fn is_in<'a>(file: &Path, files: impl IntoIterator<Item = &'a PathBuf>) -> bool {
    files.into_iter().any(|taken| file.starts_with(taken))
}

/// The files that an operation moves or deletes.
fn taken_by(op: &FileOp) -> Vec<PathBuf> {
    let renamed: Vec<_>;
    let items = match op {
        FileOp::RenameMany { items } => {
            renamed = items.iter().map(|(item, _)| item.clone()).collect();
            &renamed[..]
        }
        FileOp::Trash { items }
        | FileOp::Delete { items }
        | FileOp::NewFolder { items, .. }
        | FileOp::Transfer {
            items,
            how: Transfer::Move,
            ..
        } => &items[..],
        FileOp::Rename { item, .. } => std::slice::from_ref(item),
        FileOp::Undo => return history::files_of_undo(),
        _ => &[],
    };
    let items = items.iter().filter_map(|item| item.path.as_local());
    items.map(Path::to_owned).collect()
}

/// Starts an operation for this window. A film or song among its files is closed first, since
/// Windows does not move a file that is open.
pub(crate) fn send(window: &mut WindowState, engine: &Engine, op: FileOp) -> OpId {
    let taken = taken_by(&op);
    #[cfg(feature = "video")]
    {
        let playing = window.viewer.film.open_file();
        if playing.is_some_and(|(_, _, file)| is_in(file, &taken)) {
            queue::close_file(&mut window.viewer);
            window.dirty |= Dirty::all();
        }
    }
    let id = engine.send(Command::File(op));
    window.files.ops.push(id);
    window.files.taken.push((id, taken));
    leave::began(id);
    id
}

/// One event of the engine. Every window gets every event.
pub(crate) fn event(window: &mut WindowState, event: &Event, engine: &Engine) {
    done::listed(window, engine, event);
    if let Event::FilesDone { op, report } = event {
        history::ended(*op, report);
    }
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
            window.files.taken.retain(|(open, _)| open != op);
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
