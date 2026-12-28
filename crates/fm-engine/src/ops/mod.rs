//! Changes to files: one operation after the other on a thread of its own.
//!
//! An operation gets an [`OpCx`] for progress, questions and the stop sign, and returns what it has
//! done. [`run`] says which file does what. The interface gets the answers as events.

mod batch_rename;
mod companions;
mod copy;
mod journal;
mod remote;
mod rename;
#[cfg(test)]
mod tests;
mod trash;

use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use fm_core::{Cancel, Location, VfsError, VfsErrorKind};

use crate::core::Input;
use crate::remotes::Remotes;
use crate::runtime::Shared;
use crate::{Event, OpId};
use journal::{Journal, Step};

pub(crate) use remote::Handed;
#[cfg(feature = "net")]
pub(crate) use remote::remove_parts;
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
    /// Brings a folder of a server with all that is in it to this computer, where it stays. Done
    /// again it brings what is new. `Servers::drop_offline` ends it.
    KeepOffline { folder: Location },
    /// Makes files on this computer for other programs, from a server or an archive. They are in
    /// `FileReport::created` in the same order. What an earlier one has brought is taken again.
    /// Refused as `TooLarge` when all of them have more than `most` bytes.
    HandOver {
        items: Vec<Location>,
        most: Option<u64>,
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
    /// A server is away, and the operation goes on when it is back.
    pub waits: bool,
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
    /// It can go on later: `Servers::unfinished` has it.
    pub paused: bool,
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
            paused: false,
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
            FileOp::KeepOffline { folder } => Some(folder),
            FileOp::HandOver { items, .. } => items.first(),
            FileOp::Undo => None,
        };
        if let Some(at) = at.filter(|_| !self.cancelled) {
            self.failed.push((at.clone(), Arc::new(error)));
        }
    }
}

/// Does one operation and writes into `report` what has changed, also when it fails halfway.
fn run(
    op: &FileOp,
    remotes: &Remotes,
    cx: &OpCx<'_>,
    report: &mut FileReport,
) -> Result<(), VfsError> {
    match op {
        op if remote::concerns(op) => remote::run(op, remotes, cx, report),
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
        FileOp::KeepOffline { .. } | FileOp::HandOver { .. } => {
            Err(VfsErrorKind::Unsupported.into())
        }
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
    /// The user has cancelled it, and nobody goes on with it.
    given_up: &'a AtomicBool,
    /// An earlier run has done a part of it.
    pub goes_on: bool,
}

#[allow(dead_code, reason = "the operations are still to come")]
impl OpCx<'_> {
    /// Remembers how to take back what was done. Call it once, at the end.
    pub fn keep(&self, steps: Vec<Step>, report: &mut FileReport) {
        report.can_undo = !steps.is_empty();
        let journal = self.journal.lock();
        journal.unwrap_or_else(PoisonError::into_inner).add(steps);
    }

    pub fn is_given_up(&self) -> bool {
        self.given_up.load(Ordering::Relaxed)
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
    given_up: Arc<AtomicBool>,
}

struct Known {
    id: OpId,
    cancel: Cancel,
    answers: Sender<Answer>,
    given_up: Arc<AtomicBool>,
}

/// The operations that run and wait. Those with servers have a line of their own, since they can
/// take long. Somebody waits for files that are handed over, so these wait for nothing else.
#[derive(Default)]
pub(crate) struct Ops {
    here: Arc<Queue>,
    remote: Arc<Queue>,
    handed: Arc<Queue>,
}

#[derive(Default)]
struct Queue {
    state: Mutex<State>,
    journal: Mutex<Journal>,
}

#[derive(Default)]
struct State {
    waiting: VecDeque<Job>,
    /// All that have not ended.
    known: Vec<Known>,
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
    pub fn start(&self, shared: &Arc<Shared>, remotes: &Arc<Remotes>, id: OpId, op: FileOp) {
        let queue = if matches!(op, FileOp::HandOver { .. }) {
            &self.handed
        } else if remote::concerns(&op) {
            &self.remote
        } else {
            &self.here
        };
        let cancel = Cancel::new();
        let (sender, answers) = channel();
        let given_up = Arc::<AtomicBool>::default();
        let mut state = queue.state();
        state.known.push(Known {
            id,
            cancel: cancel.clone(),
            answers: sender,
            given_up: Arc::clone(&given_up),
        });
        state.waiting.push_back(Job {
            id,
            op,
            cancel,
            answers,
            given_up,
        });
        if std::mem::replace(&mut state.is_running, true) {
            return;
        }
        drop(state);
        let (own, remotes) = (Arc::clone(queue), Arc::clone(remotes));
        let started = shared.spawn("files", move |shared| {
            while let Some(job) = own.next() {
                work(shared, &remotes, &own, job);
            }
        });
        if !started {
            queue.state().is_running = false;
        }
    }

    pub fn answer(&self, op: OpId, answer: Answer) {
        for queue in self.all() {
            if let Some(known) = queue.state().known.iter().find(|known| known.id == op) {
                // It may have been stopped a moment ago.
                let _ = known.answers.send(answer);
            }
        }
    }

    /// False when it is no operation of these, or has ended.
    pub fn cancel(&self, op: OpId) -> bool {
        self.stop(op, true)
    }

    /// Stops a transfer with a server so that it can go on later. Others are cancelled.
    pub fn pause(&self, op: OpId) -> bool {
        self.stop(op, false)
    }

    /// The program ends. What goes on with a server goes on after the next start.
    pub fn pause_remote(&self) {
        for queue in [&self.remote, &self.handed] {
            for known in &queue.state().known {
                known.cancel.cancel();
            }
        }
    }

    fn all(&self) -> [&Arc<Queue>; 3] {
        [&self.here, &self.remote, &self.handed]
    }

    fn stop(&self, op: OpId, given_up: bool) -> bool {
        self.all().into_iter().any(|queue| {
            let state = queue.state();
            let known = state.known.iter().find(|known| known.id == op);
            if let Some(known) = known {
                known.given_up.store(given_up, Ordering::Relaxed);
                known.cancel.cancel();
            }
            known.is_some()
        })
    }
}

impl Drop for Ops {
    /// The engine is gone, so nobody can answer.
    fn drop(&mut self) {
        for queue in self.all() {
            for known in &queue.state().known {
                known.cancel.cancel();
            }
        }
    }
}

fn work(shared: &Shared, remotes: &Remotes, queue: &Queue, job: Job) {
    // What waits in the line behind the one that runs is written down too.
    let is_kept = remote::concerns(&job.op) && matches!(job.op, FileOp::Transfer { .. });
    let goes_on = is_kept && remotes.keep_transfer(&job.op);
    let mut report = FileReport::new(job.op.clone());
    let cx = OpCx {
        op: job.id,
        cancel: &job.cancel,
        journal: &queue.journal,
        shared,
        answers: &job.answers,
        given_up: &job.given_up,
        goes_on,
    };
    if let Err(error) = run(&job.op, remotes, &cx, &mut report) {
        report.fail(error);
    }
    if is_kept {
        report.paused = report.cancelled && !cx.is_given_up();
        if !report.paused {
            remotes.drop_transfer(&job.op);
        }
    }
    queue.state().known.retain(|known| known.id != job.id);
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
