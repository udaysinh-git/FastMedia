//! What was done, so that it can be taken back.

use std::collections::HashSet;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::PoisonError;

use fm_core::{VfsError, VfsErrorKind};

use super::rename::{at, failed, move_to, patient};
use super::trash::{self, Trashed};
use super::{FileReport, OpCx, copy};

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
    /// A folder that was empty after everything in it had moved.
    Removed(PathBuf),
    /// A new file, or a new folder with all that is in it. It goes to the trash, because the
    /// original can be gone by now.
    Copied(PathBuf),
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
    let last = last.unwrap_or_default();
    // The trash knows a file by its old place, so a copy must not go there from the same one.
    let replaced: HashSet<PathBuf> = last
        .iter()
        .filter_map(|step| match step {
            Step::Trashed(item) => Some(item.from().to_owned()),
            _ => None,
        })
        .collect();
    let mut left = Vec::new();
    let mut trashed = Vec::new();
    for step in last.into_iter().rev() {
        if cx.cancel.is_cancelled() {
            report.cancelled = true;
            left.push(step);
            continue;
        }
        match step {
            Step::Trashed(item) => trashed.push(item),
            Step::Moved { from, to } => {
                match back(&to, &from, cx, report) {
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
            Step::Removed(folder) => {
                if let Err(error) = fs::create_dir(&folder)
                    && error.kind() != ErrorKind::AlreadyExists
                {
                    report
                        .failed
                        .push((at(&folder), failed(&folder, error).into()));
                }
                report.touched(&folder);
            }
            Step::Copied(new) => {
                if fs::symlink_metadata(&new).is_err() {
                    continue;
                }
                let result = patient(cx, || {
                    let mut path = new.clone();
                    if replaced.contains(&new) {
                        path = copy::free(&new, new.is_dir());
                        move_to(&new, &path)?;
                    }
                    trash::put(&path)
                });
                match result {
                    Ok(_) => report.gone.push(at(&new)),
                    Err(error) => {
                        if may_work_later(&error) {
                            left.push(Step::Copied(new.clone()));
                        }
                        report.failed.push((at(&new), error.into()));
                    }
                }
                report.touched(&new);
            }
            Step::Made(folder) => {
                if fs::remove_dir(&folder).is_ok() {
                    report.gone.push(at(&folder));
                }
                report.touched(&folder);
            }
        }
    }
    if cx.cancel.is_cancelled() {
        // Something can still be in their places.
        left.extend(trashed.drain(..).map(Step::Trashed));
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

/// The way back can lead to another drive, as the way there did.
fn back(from: &Path, to: &Path, cx: &OpCx<'_>, report: &mut FileReport) -> Result<(), VfsError> {
    if !copy::is_other_drive(from, to.parent().unwrap_or(to)) {
        match patient(cx, || move_to(from, to)) {
            Err(error) if error.kind == VfsErrorKind::CrossesVolumes => {}
            result => return result,
        }
    }
    copy::carry(from, to, cx, report)
}

fn may_work_later(error: &VfsError) -> bool {
    matches!(
        error.kind,
        VfsErrorKind::AlreadyExists
            | VfsErrorKind::Busy
            | VfsErrorKind::Cancelled
            | VfsErrorKind::NoSpace
    )
}
