//! Which window takes files that arrive from the system, and how files of other processes get to
//! the event loop.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use fm_config::OpenRule;
use fm_core::{Mark, Timeline, ViewId};
use fm_instance::{Arrival, Collector, Opening, Owner, Request, Server};

use crate::event_loop::ShellError;
use crate::shutdown;
use crate::startup::{Mailbox, Message, Startup, leave, spawn};
use crate::state::{Mode, Origin};

/// The folder is listed after this time even if no frame of the first file could be presented.
const LIST_AFTER: Duration = Duration::from_secs(2);
/// The thread waits for other processes and cannot wait for the window as well, so it looks. This
/// happens only while the program starts.
const LOOK: Duration = Duration::from_millis(10);

/// Files that were opened together, from the command line, another instance or the system.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct OpenRequest {
    /// Absolute. A single folder opens the browser. Empty opens the start page.
    pub paths: Vec<PathBuf>,
    pub new_window: bool,
    /// Lets the window come to the front on Wayland and X11.
    pub activation: Option<String>,
    /// The request before with the rest of its selection: the files belong in the same window, and
    /// the first one is already open there.
    pub joins: bool,
}

/// What [`place_open`] has to know about an open window.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WindowSummary {
    pub view: ViewId,
    pub mode: Mode,
    /// Playing, comparing or with unsaved edits, so its contents must not be replaced.
    pub busy: bool,
    /// Rises with every focus. The window with the highest number was used last. 0 before the
    /// first focus.
    pub last_used: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Placement {
    New { mode: Mode },
    Reuse(ViewId),
}

/// The table "Which mode opens" of the UI spec, section 3. A pure function: looks at no file, so
/// the caller says in `is_folder` whether the only path is a folder.
pub fn place_open(
    request: &OpenRequest,
    is_folder: bool,
    windows: &[WindowSummary],
    rule: OpenRule,
) -> Placement {
    let browser = is_folder || request.paths.is_empty();
    let is_idle = |w: &&WindowSummary| matches!(w.mode, Mode::Viewer { .. }) && !w.busy;
    // A window without a focus so far has just been opened.
    let last_used = windows
        .iter()
        .max_by_key(|w| (w.last_used == 0, w.last_used, w.view.0));
    let target = match rule {
        _ if request.new_window => None,
        OpenRule::AlwaysNew => None,
        OpenRule::AlwaysSame => last_used,
        OpenRule::Automatic if browser && !request.joins => None,
        OpenRule::Automatic => last_used.filter(is_idle),
    };
    // Without a window to reuse, the first file of the selection has got the newest one.
    let target = target.or_else(|| {
        let newest = windows.iter().max_by_key(|w| w.view.0);
        newest.filter(|w| request.joins && (browser || w.mode != Mode::Browser))
    });
    match target {
        Some(window) => Placement::Reuse(window.view),
        None if browser => Placement::New {
            mode: Mode::Browser,
        },
        None => Placement::New {
            mode: Mode::Viewer {
                from: Origin::System,
            },
        },
    }
}

/// Opens the files of other processes in this one, and of the command line together with them.
pub struct Openings {
    /// `None` once somebody has taken what is left.
    running: Arc<Mutex<Option<Running>>>,
}

struct Running {
    server: Server,
    thread: JoinHandle<()>,
    mailbox: Arc<Mailbox>,
}

impl Openings {
    /// Call it before the event loop runs. `own` holds the files that `startup` was made with. They
    /// are opened as a set from here, because others of the same selection may still arrive.
    pub fn start(startup: &mut Startup, owner: Owner, own: Request) -> Result<Self, ShellError> {
        let Owner { server, arrivals } = owner;
        startup.files.clear();
        let mailbox = startup.mailbox.clone();
        let thread = {
            let mailbox = mailbox.clone();
            spawn("openings", move || collect(&mailbox, &arrivals, own))?
        };
        let running = Running {
            server,
            thread,
            mailbox,
        };
        Ok(Self {
            running: Arc::new(Mutex::new(Some(running))),
        })
    }

    /// When the end of the program hangs, `open` gets what [`Openings::finish`] would return.
    pub fn rescue(&self, open: impl FnOnce(Vec<OpenRequest>) + Send + 'static) {
        let running = Arc::clone(&self.running);
        shutdown::before_the_watchdog(move || open(finish(&running)));
    }

    /// Frees the channel. Returns what other processes have handed over after the last window was
    /// closed. They have ended, so somebody else has to open it.
    pub fn finish(self) -> Vec<OpenRequest> {
        finish(&self.running)
    }
}

fn finish(running: &Mutex<Option<Running>>) -> Vec<OpenRequest> {
    let running = running
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    let Some(running) = running else {
        return Vec::new();
    };
    drop(running.server);
    leave(running.thread);
    let mut left = Vec::new();
    for message in running.mailbox.take() {
        if let Message::Open(request, is_folder) = message {
            queue(&mut left, request, is_folder);
        }
    }
    // The window of the others is closed.
    let left = left.into_iter().filter(|(request, _)| !request.joins);
    left.map(|(request, _)| request).collect()
}

/// Runs until the server ends.
fn collect(mailbox: &Mailbox, arrivals: &Receiver<Arrival>, own: Request) {
    let mut collector = Collector::default();
    let mut queued = Vec::new();
    // The window of the start exists already, and listing the folder must not delay its picture.
    let mut list_at = None;
    if !own.files.is_empty() {
        let is_folder = is_folder(&own);
        let mut request = to_open(own.clone());
        request.joins = true;
        queue(&mut queued, request, is_folder);
        collector.add(own, Instant::now(), is_folder);
        list_at = Some(Instant::now() + LIST_AFTER);
    }
    loop {
        let now = Instant::now();
        let is_shown =
            || Timeline::global().get(Mark::FirstPresent).is_some() || mailbox.is_started();
        list_at = list_at.filter(|at| now < *at && !is_shown());
        if list_at.is_none() {
            send(mailbox, &mut queued);
        }
        let look = list_at.map(|_| now + LOOK);
        let next = match [collector.due(), look].into_iter().flatten().min() {
            Some(at) => arrivals.recv_timeout(at.saturating_duration_since(now)),
            None => arrivals.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        let openings = match next {
            Ok(Arrival { request, at }) => {
                let is_folder = is_folder(&request);
                collector.add(request, at, is_folder)
            }
            Err(RecvTimeoutError::Timeout) => Vec::from_iter(collector.take_due(Instant::now())),
            Err(RecvTimeoutError::Disconnected) => {
                add(&mut queued, collector.finish());
                return send(mailbox, &mut queued);
            }
        };
        add(&mut queued, openings);
    }
}

/// Can take seconds in a network folder.
fn is_folder(request: &Request) -> bool {
    matches!(&request.files[..], [path] if path.is_dir())
}

fn to_open(request: Request) -> OpenRequest {
    OpenRequest {
        paths: request.files,
        new_window: request.new_window,
        activation: request.activation,
        joins: false,
    }
}

fn add(queued: &mut Vec<(OpenRequest, bool)>, openings: impl IntoIterator<Item = Opening>) {
    for opening in openings {
        let request = OpenRequest {
            joins: opening.joins,
            ..to_open(opening.request)
        };
        queue(queued, request, opening.is_folder);
    }
}

/// A whole selection takes the place of its first file when that has not been opened yet.
fn queue(queued: &mut Vec<(OpenRequest, bool)>, mut request: OpenRequest, is_folder: bool) {
    if request.joins
        && let Some((before, _)) = queued.pop()
    {
        request.joins = before.joins;
    }
    queued.push((request, is_folder));
}

fn send(mailbox: &Mailbox, queued: &mut Vec<(OpenRequest, bool)>) {
    for (request, is_folder) in queued.drain(..) {
        mailbox.send(Message::Open(request, is_folder));
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;
    use std::thread;

    use super::*;

    const VIEWER: Mode = Mode::Viewer {
        from: Origin::System,
    };
    const NEW_VIEWER: Placement = Placement::New { mode: VIEWER };
    const NEW_BROWSER: Placement = Placement::New {
        mode: Mode::Browser,
    };

    fn window(view: u32, mode: Mode, last_used: u64) -> WindowSummary {
        WindowSummary {
            view: ViewId(view),
            mode,
            busy: false,
            last_used,
        }
    }

    fn files(names: &[&str]) -> OpenRequest {
        OpenRequest {
            paths: names.iter().map(PathBuf::from).collect(),
            ..OpenRequest::default()
        }
    }

    fn reuse(view: u32) -> Placement {
        Placement::Reuse(ViewId(view))
    }

    #[test]
    fn the_first_window_follows_the_table() {
        let place = |names: &[&str], is_folder| {
            place_open(&files(names), is_folder, &[], OpenRule::Automatic)
        };
        assert_eq!(place(&["a"], false), NEW_VIEWER);
        assert_eq!(place(&["a", "b"], false), NEW_VIEWER);
        assert_eq!(place(&["folder"], true), NEW_BROWSER);
        assert_eq!(place(&[], false), NEW_BROWSER);
    }

    #[test]
    fn a_second_file_goes_to_an_idle_viewer_that_was_used_last() {
        let place = |windows: &[WindowSummary]| {
            place_open(&files(&["a"]), false, windows, OpenRule::Automatic)
        };
        let viewer = window(0, VIEWER, 2);
        let browser = window(1, Mode::Browser, 1);
        assert_eq!(place(&[viewer, browser]), reuse(0));
        assert_eq!(place(&[window(3, VIEWER, 1), viewer]), reuse(0));
        let browser = window(1, Mode::Browser, 3);
        assert_eq!(place(&[viewer, browser]), NEW_VIEWER);
        assert_eq!(place(&[viewer, window(1, Mode::Look, 3)]), NEW_VIEWER);
        let playing = WindowSummary {
            busy: true,
            ..viewer
        };
        assert_eq!(place(&[playing]), NEW_VIEWER);
    }

    #[test]
    fn a_folder_or_nothing_leaves_a_viewer_alone() {
        let windows = [window(0, VIEWER, 1)];
        let folder = place_open(&files(&["f"]), true, &windows, OpenRule::Automatic);
        assert_eq!(folder, NEW_BROWSER);
        let nothing = place_open(&files(&[]), false, &windows, OpenRule::Automatic);
        assert_eq!(nothing, NEW_BROWSER);
    }

    #[test]
    fn the_setting_forces_a_window() {
        let windows = [window(0, VIEWER, 1), window(1, Mode::Browser, 2)];
        let place = |request: &OpenRequest, rule| place_open(request, false, &windows, rule);
        assert_eq!(place(&files(&["a"]), OpenRule::AlwaysNew), NEW_VIEWER);
        assert_eq!(place(&files(&["a"]), OpenRule::AlwaysSame), reuse(1));
        let request = OpenRequest {
            new_window: true,
            ..files(&["a"])
        };
        assert_eq!(place(&request, OpenRule::AlwaysSame), NEW_VIEWER);
        let none = place_open(&files(&["a"]), false, &[], OpenRule::AlwaysSame);
        assert_eq!(none, NEW_VIEWER);
    }

    /// Opens a file and then its selection, with and without a focus in between.
    #[test]
    fn a_selection_follows_its_first_file() {
        let starts = [
            vec![window(0, VIEWER, 1)],
            vec![window(0, VIEWER, 0)],
            vec![window(0, VIEWER, 1), window(1, Mode::Browser, 2)],
            vec![window(0, Mode::Browser, 0), window(1, VIEWER, 4)],
            vec![window(0, VIEWER, 3), window(1, VIEWER, 2)],
        ];
        let rules = [
            OpenRule::Automatic,
            OpenRule::AlwaysNew,
            OpenRule::AlwaysSame,
        ];
        for start in &starts {
            for rule in rules {
                for focus in [0, 9] {
                    let mut windows = start.clone();
                    let first = match place_open(&files(&["a"]), false, &windows, rule) {
                        Placement::New { mode } => {
                            windows.push(window(7, mode, focus));
                            ViewId(7)
                        }
                        Placement::Reuse(view) => view,
                    };
                    let set = OpenRequest {
                        joins: true,
                        ..files(&["a", "b"])
                    };
                    let placed = place_open(&set, false, &windows, rule);
                    assert_eq!(placed, Placement::Reuse(first), "{rule:?} {start:?}");
                }
            }
        }
    }

    #[test]
    fn a_selection_without_its_window_gets_another() {
        let set = OpenRequest {
            joins: true,
            ..files(&["a", "b"])
        };
        let windows = [window(0, Mode::Browser, 1)];
        let placed = place_open(&set, false, &windows, OpenRule::Automatic);
        assert_eq!(placed, NEW_VIEWER);
    }

    fn arrival(name: &str) -> Arrival {
        Arrival {
            request: Request {
                files: vec![name.into()],
                ..Request::default()
            },
            at: Instant::now(),
        }
    }

    fn opened(mailbox: &Mailbox) -> Vec<(OpenRequest, bool)> {
        let messages = mailbox.take().into_iter();
        messages
            .filter_map(|message| match message {
                Message::Open(request, is_folder) => Some((request, is_folder)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_first_file_opens_before_the_selection_ends() {
        let (sender, arrivals) = channel();
        let mailbox = Arc::<Mailbox>::default();
        let thread = {
            let mailbox = mailbox.clone();
            thread::spawn(move || collect(&mailbox, &arrivals, Request::default()))
        };
        let begun = Instant::now();
        sender.send(arrival("a")).unwrap();
        let mut all = Vec::new();
        while all.is_empty() {
            assert!(begun.elapsed() < Duration::from_secs(20));
            thread::sleep(Duration::from_millis(1));
            all = opened(&mailbox);
        }
        assert_eq!(all[0], (files(&["a"]), false));
        for name in ["b", "c", "d", "e"] {
            sender.send(arrival(name)).unwrap();
        }
        drop(sender);
        thread.join().unwrap();
        all.extend(opened(&mailbox));
        // A busy machine can leave a gap after the first file.
        let count: usize = all.iter().skip(1).map(|(r, _)| r.paths.len()).sum();
        assert!((4..=6).contains(&count), "{all:?}");
    }

    #[test]
    fn the_command_line_and_later_files_are_one_set() {
        let (sender, arrivals) = channel();
        for name in ["b", "c"] {
            sender.send(arrival(name)).unwrap();
        }
        drop(sender);
        let mailbox = Mailbox::default();
        collect(&mailbox, &arrivals, arrival("a").request);
        let set = OpenRequest {
            joins: true,
            ..files(&["a", "b", "c"])
        };
        assert_eq!(opened(&mailbox), [(set, false)]);
    }

    /// A damaged file shows a message and no picture, and its folder does not wait for one.
    #[test]
    fn a_first_file_without_a_picture_gets_its_folder_at_once() {
        let (sender, arrivals) = channel();
        let mailbox = Arc::<Mailbox>::default();
        let begun = Instant::now();
        let thread = {
            let mailbox = mailbox.clone();
            thread::spawn(move || collect(&mailbox, &arrivals, arrival("a").request))
        };
        mailbox.started();
        while opened(&mailbox).is_empty() {
            assert!(begun.elapsed() < LIST_AFTER, "it has waited for a picture");
            thread::sleep(Duration::from_millis(1));
        }
        drop(sender);
        thread.join().unwrap();
    }

    #[test]
    fn a_selection_replaces_its_first_file_while_it_waits() {
        let set = OpenRequest {
            joins: true,
            ..files(&["a", "b"])
        };
        let mut queued = Vec::new();
        queue(&mut queued, files(&["a"]), false);
        queue(&mut queued, set.clone(), false);
        assert_eq!(queued, [(files(&["a", "b"]), false)]);
        let mut queued = Vec::new();
        queue(&mut queued, set.clone(), false);
        assert_eq!(queued, [(set, false)]);
    }
}
