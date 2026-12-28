//! What the next undo takes back and what a redo repeats, for all windows. The journal of the
//! engine knows how to take a change back, and this knows what the change was.

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

use fm_engine::{FileOp, FileReport, OpId};

/// As many as the journal keeps.
const KEPT: usize = 100;

#[derive(Default)]
struct History {
    /// The last one is undone first.
    done: Vec<Change>,
    /// The last one is repeated first.
    undone: Vec<FileOp>,
    /// Under way for the second time, so the others in `undone` stay.
    repeated: Option<FileOp>,
    /// Every window hears of the end of an operation.
    heard: Option<OpId>,
}

struct Change {
    op: FileOp,
    /// What an undo takes from its place.
    files: Vec<PathBuf>,
}

impl History {
    fn ended(&mut self, id: OpId, report: &FileReport) {
        if self.heard.replace(id) == Some(id) {
            return;
        }
        if report.op == FileOp::Undo {
            // What could not be put back waits for the next undo.
            if report.can_undo {
                return;
            }
            let last = self.done.pop().filter(|_| report.failed.is_empty());
            self.undone.extend(last.map(|change| change.op));
            return;
        }
        let is_repeated = self.repeated.take_if(|op| *op == report.op).is_some();
        if !report.can_undo {
            return;
        }
        if !is_repeated {
            self.undone.clear();
        }
        if self.done.len() == KEPT {
            self.done.remove(0);
        }
        let moved = report.moved.iter().map(|(_, now)| now);
        let files = report.created.iter().chain(moved);
        let files = files.filter_map(|file| Some(file.path.as_local()?.to_owned()));
        self.done.push(Change {
            files: files.collect(),
            op: report.op.clone(),
        });
    }

    fn again(&mut self) -> Option<FileOp> {
        let op = self.undone.pop()?;
        self.repeated = Some(op.clone());
        Some(op)
    }
}

static HISTORY: Mutex<Option<History>> = Mutex::new(None);

fn history() -> MutexGuard<'static, Option<History>> {
    HISTORY.lock().unwrap_or_else(PoisonError::into_inner)
}

/// An operation of any window has ended.
pub(super) fn ended(id: OpId, report: &FileReport) {
    history().get_or_insert_default().ended(id, report);
}

/// The files that the next undo moves or deletes.
pub(super) fn files_of_undo() -> Vec<PathBuf> {
    let history = history();
    let last = history.as_ref().and_then(|history| history.done.last());
    last.map(|change| change.files.clone()).unwrap_or_default()
}

pub(crate) fn has_redo() -> bool {
    let history = history();
    history.as_ref().is_some_and(|all| !all.undone.is_empty())
}

/// The operation that was undone last, to be sent once more.
pub(crate) fn redo() -> Option<FileOp> {
    history().as_mut()?.again()
}

#[cfg(test)]
mod tests {
    use fm_core::{Location, PlaceId, VPath};

    use super::*;

    fn trash(name: &str) -> FileOp {
        let item = Location {
            place: PlaceId::LOCAL,
            path: VPath::local(name),
            member: None,
        };
        FileOp::Trash { items: vec![item] }
    }

    fn report(op: FileOp, can_undo: bool) -> FileReport {
        FileReport {
            op,
            moved: Vec::new(),
            created: Vec::new(),
            gone: Vec::new(),
            failed: Vec::new(),
            cancelled: false,
            can_undo,
            folders: Vec::new(),
        }
    }

    #[test]
    fn a_redo_repeats_what_was_undone_until_something_else_happens() {
        let mut history = History::default();
        let mut id = 0;
        let mut end = |history: &mut History, op, can_undo| {
            id += 1;
            // Two windows hear of it.
            history.ended(OpId(id), &report(op, can_undo));
            history.ended(OpId(id), &report(FileOp::Undo, false));
        };
        end(&mut history, trash("a"), true);
        end(&mut history, trash("b"), true);
        assert_eq!(history.done.len(), 2);
        end(&mut history, FileOp::Undo, false);
        end(&mut history, FileOp::Undo, false);
        assert_eq!(history.again(), Some(trash("a")));
        end(&mut history, trash("a"), true);
        assert_eq!(history.undone, [trash("b")]);
        // One that is only half undone is still there for the next undo.
        end(&mut history, FileOp::Undo, true);
        assert_eq!(history.done.len(), 1);
        end(&mut history, trash("c"), true);
        assert_eq!(history.again(), None);
    }
}
