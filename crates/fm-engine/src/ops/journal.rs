//! What was done, so that it can be taken back.

use std::fs;
use std::path::PathBuf;
use std::sync::PoisonError;

use fm_core::{VfsError, VfsErrorKind};

use super::rename::{at, move_to, patient};
use super::trash::{self, Trashed};
use super::{FileReport, OpCx};

/// Operations that are remembered.
const KEPT: usize = 100;

/// One change that has happened.
pub(crate) enum Step {
    Trashed(Trashed),
    Moved {
        from: PathBuf,
        to: PathBuf,
    },
    /// A new folder. It only goes when it is empty.
    Made(PathBuf),
}

/// The operations of this run that can be undone, the last one at the end.
#[derive(Default)]
pub(crate) struct Journal {
    done: Vec<Vec<Step>>,
}

impl Journal {
    /// The steps of one operation in their order.
    pub fn add(&mut self, steps: Vec<Step>) {
        if steps.is_empty() {
            return;
        }
        if self.done.len() == KEPT {
            self.done.remove(0);
        }
        self.done.push(steps);
    }
}

/// What cannot be put back because something is in its place waits for the next try.
pub(super) fn undo(cx: &OpCx<'_>, report: &mut FileReport) -> Result<(), VfsError> {
    let last = {
        let mut journal = cx.journal.lock().unwrap_or_else(PoisonError::into_inner);
        journal.done.pop()
    };
    let mut left = Vec::new();
    let mut trashed = Vec::new();
    for step in last.into_iter().flatten().rev() {
        match step {
            Step::Trashed(item) => trashed.push(item),
            Step::Moved { from, to } => {
                match patient(cx, || move_to(&to, &from)) {
                    Ok(()) => report.moved.push((at(&to), at(&from))),
                    Err(error) => {
                        if may_work_later(&error) {
                            left.push(Step::Moved {
                                from: from.clone(),
                                to: to.clone(),
                            });
                        }
                        report.failed.push((at(&to), error.into()));
                    }
                }
                report.touched(&to);
                report.touched(&from);
            }
            Step::Made(folder) => {
                if fs::remove_dir(&folder).is_ok() {
                    report.gone.push(at(&folder));
                }
                report.touched(&folder);
            }
        }
    }
    for (item, result) in trash::restore(trashed) {
        report.touched(item.from());
        match result {
            Ok(()) => report.created.push(at(item.from())),
            Err(error) => {
                let may_work = may_work_later(&error);
                report.failed.push((at(item.from()), error.into()));
                if may_work {
                    left.push(Step::Trashed(item));
                }
            }
        }
    }
    left.reverse();
    cx.keep(left, report);
    Ok(())
}

fn may_work_later(error: &VfsError) -> bool {
    matches!(error.kind, VfsErrorKind::AlreadyExists | VfsErrorKind::Busy)
}
