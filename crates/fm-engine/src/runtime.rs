//! The threads around [`Core`]: one that decides, one for the focus, a pool for the rest, and one
//! for each running listing. All of them sleep when there is nothing to do.

use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use fm_core::{DecodeError, Demand, StartupGuard, Subsystem, VfsError, VfsErrorKind, ViewId};
use fm_vfs::Watcher;

use crate::core::{Core, Input, Output};
use crate::front::{Front, Outbox};
use crate::job::{Bench, Done, Job, Outcome, Progress, run};
use crate::thumbs::index::{self, IndexDone, IndexJob};
use crate::thumbs::{self, ThumbDone, ThumbJob, ThumbOutcome};
use crate::{Event, Notice, Wake};

/// The decoders of some formats need deep stacks.
const STACK: usize = 8 << 20;

/// Between the interface, the workers and the scheduler. Every lock here is held only to move a
/// few values.
pub(crate) struct Shared {
    mail: Mutex<Mail>,
    arrived: Condvar,
    outbox: Mutex<Posted>,
    pub front: Mutex<Front>,
    pub bench: Bench,
    wake: Wake,
    alive: Mutex<usize>,
    ended: Condvar,
}

#[derive(Default)]
struct Mail {
    inputs: VecDeque<Input>,
    /// Only the last demand of a view counts.
    demands: Vec<(ViewId, Box<Demand>)>,
    stop: bool,
}

#[derive(Default)]
struct Posted {
    changes: Outbox,
    /// The interface has been woken and has not come yet.
    woken: bool,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    pub fn new(wake: Wake, bench: Bench) -> Arc<Self> {
        Arc::new(Self {
            mail: Mutex::default(),
            arrived: Condvar::new(),
            outbox: Mutex::default(),
            front: Mutex::default(),
            bench,
            wake,
            alive: Mutex::new(0),
            ended: Condvar::new(),
        })
    }

    pub fn send(&self, input: Input) {
        lock(&self.mail).inputs.push_back(input);
        self.arrived.notify_one();
    }

    pub fn set_demand(&self, view: ViewId, demand: Box<Demand>) {
        let mut mail = lock(&self.mail);
        match mail.demands.iter_mut().find(|(known, _)| *known == view) {
            Some((_, waiting)) if waiting.rev > demand.rev => return,
            Some((_, waiting)) => *waiting = demand,
            None => mail.demands.push((view, demand)),
        }
        drop(mail);
        self.arrived.notify_one();
    }

    pub fn close_view(&self, view: ViewId) {
        let mut mail = lock(&self.mail);
        mail.demands.retain(|(known, _)| *known != view);
        mail.inputs.push_back(Input::CloseView(view));
        drop(mail);
        self.arrived.notify_one();
    }

    pub fn stop(&self) {
        lock(&self.mail).stop = true;
        self.arrived.notify_one();
    }

    /// Work that nobody waits for ends then.
    pub fn is_stopped(&self) -> bool {
        lock(&self.mail).stop
    }

    /// Waits until all threads have ended, for at most `limit`.
    pub fn wait_for_end(&self, limit: Duration) {
        let alive = lock(&self.alive);
        let result = self.ended.wait_timeout_while(alive, limit, |n| *n > 0);
        let (alive, _) = result.unwrap_or_else(PoisonError::into_inner);
        if *alive > 0 {
            tracing::warn!(threads = *alive, "some threads did not stop in time");
        }
    }

    pub fn drain(&self, events: &mut Vec<Event>) {
        let posted = std::mem::take(&mut *lock(&self.outbox));
        posted.changes.deliver(&mut lock(&self.front), events);
    }

    pub fn post(&self, changes: Outbox) {
        let mut outbox = lock(&self.outbox);
        let wake = changes.has_events() && !outbox.woken;
        outbox.woken |= wake;
        outbox.changes.append(changes);
        drop(outbox);
        if wake {
            (self.wake)();
        }
    }

    /// All messages, or an empty list at `until`. `None` ends the scheduler.
    fn receive(&self, until: Option<Instant>) -> Option<Vec<Input>> {
        let mut mail = lock(&self.mail);
        while !mail.stop && mail.inputs.is_empty() && mail.demands.is_empty() {
            mail = match until {
                None => self
                    .arrived
                    .wait(mail)
                    .unwrap_or_else(PoisonError::into_inner),
                Some(until) => {
                    let left = until.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        break;
                    }
                    let result = self.arrived.wait_timeout(mail, left);
                    result.unwrap_or_else(PoisonError::into_inner).0
                }
            };
        }
        if mail.stop {
            return None;
        }
        let mut inputs: Vec<Input> = std::mem::take(&mut mail.inputs).into();
        let demands = std::mem::take(&mut mail.demands);
        inputs.extend(demands.into_iter().map(|(view, d)| Input::Demand(view, d)));
        Some(inputs)
    }

    /// Starts a thread that counts for `wait_for_end`.
    pub fn spawn(
        self: &Arc<Self>,
        name: &str,
        work: impl FnOnce(&Arc<Self>) + Send + 'static,
    ) -> bool {
        *lock(&self.alive) += 1;
        let alive = Alive(Arc::clone(self));
        let thread = thread::Builder::new().name(name.into()).stack_size(STACK);
        // A thread that does not start drops `alive` with the closure.
        let started = thread.spawn(move || work(&alive.0));
        if let Err(error) = &started {
            tracing::error!(%error, name, "cannot start a thread");
        }
        started.is_ok()
    }
}

struct Alive(Arc<Shared>);

impl Drop for Alive {
    fn drop(&mut self) {
        *lock(&self.0.alive) -= 1;
        self.0.ended.notify_all();
    }
}

pub(crate) fn start(shared: &Arc<Shared>, core: Core) {
    let mut pool = Pool::new(Arc::clone(shared), "decode");
    pool.start_focus();
    shared.spawn("engine", move |shared| {
        let work = AssertUnwindSafe(|| schedule(shared, core, pool));
        if catch_unwind(work).is_err() {
            let mut changes = Outbox::default();
            let failed = Notice::SubsystemFailed { name: "scheduler" };
            changes.push(Event::Notice(failed));
            shared.post(changes);
        }
    });
}

fn schedule(shared: &Arc<Shared>, mut core: Core, mut pool: Pool) {
    let start = Instant::now();
    let mut index_pool = Pool::new(Arc::clone(shared), "index");
    let weak = Arc::downgrade(shared);
    let mut watcher = Watcher::new(move |changes| {
        if let Some(shared) = weak.upgrade() {
            shared.send(Input::Renamed(changes.renamed));
            shared.send(Input::FoldersChanged(changes.folders));
        }
    });
    loop {
        let timer = core.timer().map(|timer| start + timer);
        let Some(inputs) = shared.receive(timer) else {
            core.stop();
            return;
        };
        let Output {
            changes,
            abandoned,
            jobs,
            thumbs,
            index,
            lists,
            known,
            tiny,
            arrange,
            watch,
        } = core.step(start.elapsed(), inputs);
        if let Some(folders) = watch {
            let unplugs = shared.bench.unplugs.get().copied();
            watcher.watch(&folders, unplugs.unwrap_or(|_| false));
        }
        for slot in abandoned {
            pool.replace(slot);
        }
        for (slot, job) in jobs {
            pool.give(slot, Task::Picture(job));
        }
        for (slot, job) in thumbs {
            pool.give(slot, Task::Thumb(job));
        }
        for (slot, job) in index {
            index_pool.give(slot, Task::Index(job));
        }
        // Behind the threads of the sharp pictures, and before the folder they belong to.
        for batch in tiny {
            batch.upload();
        }
        shared.post(changes);
        for (run, request, cancel) in lists {
            StartupGuard::global().started(Subsystem::Listing);
            let started = shared.spawn("listing", move |shared| {
                let publish = &mut |snapshot| shared.send(Input::Listed(run, snapshot));
                let outside = &shared.bench.outside;
                let list = AssertUnwindSafe(|| outside.list(&request, &cancel, publish));
                let result = catch_unwind(list).unwrap_or(Err(VfsErrorKind::Other.into()));
                shared.send(Input::ListEnded(run, result));
            });
            if !started {
                let error = Err(VfsError::from(VfsErrorKind::Other));
                shared.send(Input::ListEnded(run, error));
            }
        }
        for (set, folder, store) in known {
            shared.spawn("thumb index", move |shared| {
                let look = AssertUnwindSafe(|| store.known(&folder));
                let known = catch_unwind(look).unwrap_or_default();
                shared.send(Input::Known(set, known));
            });
        }
        for (run, snapshot, view) in arrange {
            shared.spawn("arrange", move |shared| {
                let arranged = shared.bench.outside.arrange(&snapshot, &view);
                shared.send(Input::Arranged(run, arranged));
            });
        }
    }
}

/// Work for one thread.
enum Task {
    Picture(Job),
    Thumb(ThumbJob),
    Index(IndexJob),
}

impl Task {
    /// The answer when no thread can do it, or when the thread has panicked.
    fn crashed(&self) -> Input {
        match self {
            Self::Picture(job) => Input::Done(Box::new(Done {
                job: job.id,
                session: None,
                outcome: Outcome::Failed(DecodeError::Crashed),
            })),
            Self::Thumb(job) => Input::ThumbDone(ThumbDone {
                job: job.id,
                outcome: ThumbOutcome::Failed,
                duration: None,
                facts: Default::default(),
                more: Vec::new(),
            }),
            Self::Index(job) => Input::IndexDone(IndexDone::crashed(job.id)),
        }
    }
}

/// Threads that start with their first job. Slot 0 of the decode threads is the focus thread.
struct Pool {
    shared: Arc<Shared>,
    name: &'static str,
    threads: Vec<Option<Sender<Task>>>,
}

impl Pool {
    fn new(shared: Arc<Shared>, name: &'static str) -> Self {
        Self {
            shared,
            name,
            threads: Vec::new(),
        }
    }

    fn start_focus(&mut self) {
        self.start(0, "focus");
    }

    fn sender(&mut self, slot: usize) -> &mut Option<Sender<Task>> {
        self.start(slot, self.name)
    }

    fn start(&mut self, slot: usize, name: &str) -> &mut Option<Sender<Task>> {
        if self.threads.len() <= slot {
            self.threads.resize_with(slot + 1, || None);
        }
        let thread = &mut self.threads[slot];
        if thread.is_none() {
            let (sender, jobs) = channel();
            let started = self.shared.spawn(name, move |shared| work(shared, &jobs));
            *thread = started.then_some(sender);
        }
        thread
    }

    /// The old thread ends when its job returns.
    fn replace(&mut self, slot: usize) {
        if let Some(thread) = self.threads.get_mut(slot) {
            *thread = None;
        }
    }

    fn give(&mut self, slot: usize, task: Task) {
        let crashed = task.crashed();
        let sent = match self.sender(slot) {
            Some(thread) => thread.send(task).is_ok(),
            None => false,
        };
        if !sent {
            self.replace(slot);
            self.shared.send(crashed);
        }
    }
}

fn work(shared: &Arc<Shared>, tasks: &Receiver<Task>) {
    let mut is_behind = false;
    for task in tasks {
        let crashed = task.crashed();
        // These threads do nothing else: thumbnails have slots of their own.
        if matches!(task, Task::Thumb(_)) && !is_behind {
            is_behind = true;
            if let Some(step_back) = shared.bench.step_back.get() {
                step_back();
            }
        }
        let work = AssertUnwindSafe(|| match task {
            Task::Picture(job) => {
                let id = job.id;
                let progress = |progress| {
                    shared.send(match progress {
                        Progress::Opened(header) => Input::Opened(id, Box::new(header)),
                        Progress::Decoded => Input::Decoded(id),
                    });
                };
                Input::Done(Box::new(run(job, &shared.bench, &progress)))
            }
            Task::Thumb(job) => Input::ThumbDone(thumbs::run(&job, &shared.bench)),
            Task::Index(job) => Input::IndexDone(index::run(&job, &shared.bench)),
        });
        shared.send(catch_unwind(work).unwrap_or(crashed));
    }
}
