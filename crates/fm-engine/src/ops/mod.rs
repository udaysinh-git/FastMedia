//! Changes to files: one operation after the other on a thread of its own.
//!
//! An operation gets an [`OpCx`] for progress, questions and the stop sign, and returns what it has
//! done. [`run`] says which file does what. The interface gets the answers as events.

mod batch_rename;
mod companions;
mod copy;
mod journal;
mod rename;
#[cfg(test)]
mod tests;
mod trash;

use std::collections::VecDeque;
use std::path::Path;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use fm_core::{Cancel, Location, VfsError, VfsErrorKind};

use crate::core::Input;
use crate::runtime::Shared;
use crate::{Event, OpId};
use journal::{Journal, Step};

pub use rename::is_valid_name;

/// How often a waiting question looks whether the user has given up.
const LOOK: Duration = Duration::from_millis(100);

/// What to do with files. Every location is a file or folder that the interface has shown.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum FileOp {
    /// To the trash of the system.
    Trash { items: Vec<Location> },
    /// For good.
    Delete { items: Vec<Location> },
    /// `name` is the whole new name. A name that exists is refused.
    Rename { item: Location, name: String },
    /// All at once, so that two files can swap their names.
    RenameMany { items: Vec<(Location, String)> },
    /// Takes the next free name when `name` exists. `items` move into the new folder.
    NewFolder {
        parent: Location,
        name: String,
        items: Vec<Location>,
    },
    Transfer {
        items: Vec<Location>,
        to: Location,
        how: Transfer,
    },
    /// Takes back the last operation that can be undone.
    Undo,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Transfer {
    Copy,
    Move,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct FileProgress {
    /// Files.
    pub done: u32,
    pub total: u32,
    pub bytes_left: u64,
}

/// A file is where another one wants to go.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Conflict {
    pub from: Location,
    pub to: Location,
    /// Files that go along, such as subtitles.
    pub companions: Vec<Location>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Answer {
    pub choice: Choice,
    /// Also for the conflicts that follow.
    pub for_all: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Choice {
    KeepBoth,
    Replace,
    Skip,
}

/// What an operation has done. Empty when it has done nothing.
#[derive(Clone, Debug)]
pub struct FileReport {
    /// As it was asked for.
    pub op: FileOp,
    /// Before and after, for files that have another place or name now.
    pub moved: Vec<(Location, Location)>,
    /// New files and folders.
    pub created: Vec<Location>,
    /// Files that are not where they were and have no new place that anybody knows.
    pub gone: Vec<Location>,
    pub failed: Vec<(Location, Arc<VfsError>)>,
    /// The user has stopped it in the middle.
    pub cancelled: bool,
    /// [`FileOp::Undo`] can take it back.
    pub can_undo: bool,
    /// Folders in which something is different. The engine lists them again.
    pub folders: Vec<Location>,
}

impl FileReport {
    fn new(op: FileOp) -> Self {
        Self {
            op,
            moved: Vec::new(),
            created: Vec::new(),
            gone: Vec::new(),
            failed: Vec::new(),
            cancelled: false,
            can_undo: false,
            folders: Vec::new(),
        }
    }

    /// Something in the folder of `path` is different.
    fn touched(&mut self, path: &Path) {
        let folder = path.parent().map(rename::at);
        self.folders
            .extend(folder.filter(|folder| !self.folders.contains(folder)));
    }

    /// The error of the operation as a whole belongs to its first item.
    fn fail(&mut self, error: VfsError) {
        self.cancelled |= error.kind == VfsErrorKind::Cancelled;
        let at = match &self.op {
            FileOp::Trash { items } | FileOp::Delete { items } => items.first(),
            FileOp::Transfer { items, to, .. } => items.first().or(Some(to)),
            FileOp::Rename { item, .. } => Some(item),
            FileOp::RenameMany { items } => items.first().map(|(item, _)| item),
            FileOp::NewFolder { parent, .. } => Some(parent),
            FileOp::Undo => None,
        };
        if let Some(at) = at.filter(|_| !self.cancelled) {
            self.failed.push((at.clone(), Arc::new(error)));
        }
    }
}

/// Does one operation and writes into `report` what has changed, also when it fails halfway.
fn run(op: &FileOp, cx: &OpCx<'_>, report: &mut FileReport) -> Result<(), VfsError> {
    match op {
        FileOp::Trash { items } => trash::trash(items, cx, report),
        FileOp::Delete { items } => trash::delete(items, cx, report),
        FileOp::Rename { item, name } => rename::rename(item, name, cx, report),
        FileOp::NewFolder {
            parent,
            name,
            items,
        } => rename::new_folder(parent, name, items, cx, report),
        FileOp::RenameMany { items } => batch_rename::rename(items, cx, report),
        FileOp::Transfer { items, to, how } => copy::transfer(items, to, *how, cx, report),
        FileOp::Undo => journal::undo(cx, report),
    }
}

/// What an operation can use while it runs.
#[allow(dead_code, reason = "the operations are still to come")]
pub(crate) struct OpCx<'a> {
    op: OpId,
    /// Look at it between two files and between two blocks of a file.
    pub cancel: &'a Cancel,
    /// What can be undone.
    pub journal: &'a Mutex<Journal>,
    shared: &'a Shared,
    answers: &'a Receiver<Answer>,
}

#[allow(dead_code, reason = "the operations are still to come")]
impl OpCx<'_> {
    /// Remembers how to take back what was done. Call it once, at the end.
    pub fn keep(&self, steps: Vec<Step>, report: &mut FileReport) {
        report.can_undo = !steps.is_empty();
        let journal = self.journal.lock();
        journal.unwrap_or_else(PoisonError::into_inner).add(steps);
    }

    /// Call it at most a few times per second.
    pub fn progress(&self, progress: FileProgress) {
        let op = self.op;
        self.shared
            .send(Input::Tell(Event::FileProgress { op, progress }));
    }

    /// Asks the user and waits. The error is `Cancelled` when he has stopped the operation. The
    /// caller remembers an answer that is `for_all`.
    pub fn ask(&self, conflict: Conflict) -> Result<Answer, VfsError> {
        let (op, conflict) = (self.op, Arc::new(conflict));
        self.shared
            .send(Input::Tell(Event::FileConflict { op, conflict }));
        loop {
            match self.answers.recv_timeout(LOOK) {
                Ok(answer) => return Ok(answer),
                Err(RecvTimeoutError::Timeout) if !self.cancel.is_cancelled() => {}
                Err(_) => return Err(VfsErrorKind::Cancelled.into()),
            }
        }
    }
}

struct Job {
    id: OpId,
    op: FileOp,
    cancel: Cancel,
    answers: Receiver<Answer>,
}

/// The operations that run and wait.
#[derive(Default)]
pub(crate) struct Ops(Arc<Queue>);

#[derive(Default)]
struct Queue {
    state: Mutex<State>,
    journal: Mutex<Journal>,
}

#[derive(Default)]
struct State {
    waiting: VecDeque<Job>,
    /// All that have not ended.
    known: Vec<(OpId, Cancel, Sender<Answer>)>,
    /// A thread takes the jobs one after the other.
    is_running: bool,
}

impl Queue {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The next job, or the end of the thread.
    fn next(&self) -> Option<Job> {
        let mut state = self.state();
        let job = state.waiting.pop_front();
        state.is_running = job.is_some();
        job
    }
}

impl Ops {
    pub fn start(&self, shared: &Arc<Shared>, id: OpId, op: FileOp) {
        let cancel = Cancel::new();
        let (sender, answers) = channel();
        let mut state = self.0.state();
        state.known.push((id, cancel.clone(), sender));
        state.waiting.push_back(Job {
            id,
            op,
            cancel,
            answers,
        });
        if std::mem::replace(&mut state.is_running, true) {
            return;
        }
        drop(state);
        let queue = Arc::clone(&self.0);
        let started = shared.spawn("files", move |shared| {
            while let Some(job) = queue.next() {
                work(shared, &queue, job);
            }
        });
        if !started {
            self.0.state().is_running = false;
        }
    }

    pub fn answer(&self, op: OpId, answer: Answer) {
        if let Some((.., answers)) = self.0.state().known.iter().find(|(id, ..)| *id == op) {
            // It may have been stopped a moment ago.
            let _ = answers.send(answer);
        }
    }

    /// False when it is no operation of these, or has ended.
    pub fn cancel(&self, op: OpId) -> bool {
        let state = self.0.state();
        let known = state.known.iter().find(|(id, ..)| *id == op);
        known.map(|(_, cancel, _)| cancel.cancel()).is_some()
    }

    /// Those that wait end without a change.
    pub fn stop(&self) {
        for (_, cancel, _) in &self.0.state().known {
            cancel.cancel();
        }
    }
}

impl Drop for Ops {
    /// The engine is gone, so nobody can answer.
    fn drop(&mut self) {
        self.stop();
    }
}

fn work(shared: &Shared, queue: &Queue, job: Job) {
    let mut report = FileReport::new(job.op.clone());
    let cx = OpCx {
        op: job.id,
        cancel: &job.cancel,
        journal: &queue.journal,
        shared,
        answers: &job.answers,
    };
    if let Err(error) = run(&job.op, &cx, &mut report) {
        report.fail(error);
    }
    queue.state().known.retain(|(id, ..)| *id != job.id);
    if !report.folders.is_empty() {
        let moved = report.moved.iter().map(|(_, now)| now);
        let own = report.created.iter().chain(moved).cloned().collect();
        shared.send(Input::OwnFiles(own));
        shared.send(Input::Renamed(report.moved.clone()));
        shared.send(Input::FoldersChanged(report.folders.clone()));
    }
    shared.send(Input::Tell(Event::FilesDone {
        op: job.id,
        report: Arc::new(report),
    }));
}
