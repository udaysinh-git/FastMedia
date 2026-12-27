//! Real processes: this program starts itself again as the callers and as the owner.
#![allow(clippy::unwrap_used)] // Clippy spares only the test functions themselves.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::RecvTimeoutError;
use std::thread;
use std::time::{Duration, Instant};

use fm_instance::{Channel, Claim, Collector, Opening, Owner, Request, claim};

const LONG: Duration = Duration::from_secs(20);
const STEP: Duration = Duration::from_millis(1);
const ROLE: &str = "FM_INSTANCE_ROLE";
const FOLDER: &str = "FM_INSTANCE_FOLDER";
const HANDED_OVER: i32 = 10;
const NAMES: [&str; 5] = ["a.jpg", "b.jpg", "c.jpg", "d.jpg", "e.jpg"];

/// Kills the process when the test ends early.
struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Process {
    fn start(role: &str, folder: &Path) -> Self {
        let child = Command::new(env::current_exe().unwrap())
            .args(["--exact", "other_process", "--nocapture"])
            .env(ROLE, role)
            .env(FOLDER, folder)
            .stdout(Stdio::null())
            .spawn();
        Self(child.unwrap())
    }

    fn code(&mut self) -> Option<i32> {
        let mut code = None;
        until("the end of a process", || {
            code = self.0.try_wait().unwrap();
            code.is_some()
        });
        code.and_then(|status| status.code())
    }
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let begun = Instant::now();
    while !done() {
        assert!(begun.elapsed() < LONG, "waited too long for {what}");
        thread::sleep(STEP);
    }
}

fn own(folder: &Path) -> Option<Owner> {
    match claim(&Channel::new(folder).unwrap(), &Request::default()) {
        Claim::Owner(owner) => Some(owner),
        _ => None,
    }
}

/// Not a test by itself: what the started processes do.
#[test]
fn other_process() {
    let (Ok(role), Some(folder)) = (env::var(ROLE), env::var_os(FOLDER)) else {
        return;
    };
    let folder = PathBuf::from(folder);
    if role == "owner" {
        let _owner = own(&folder).unwrap();
        fs::write(folder.join("owned"), "").unwrap();
        thread::sleep(LONG);
        return;
    }
    fs::write(folder.join(format!("{role} ready")), "").unwrap();
    until("the start signal", || folder.join("go").exists());
    let request = Request::new(vec![folder.join(&role)], false);
    let claim = claim(&Channel::new(&folder).unwrap(), &request);
    let handed_over = matches!(claim, Claim::HandedOver);
    std::process::exit(if handed_over { HANDED_OVER } else { 1 });
}

/// What the running process opens while five others hand over a file each. `None` when the machine
/// was too busy for the limits of the channel.
fn open_five() -> Option<Vec<Opening>> {
    let folder = tempfile::tempdir().unwrap();
    let owner = own(folder.path()).unwrap();
    let mut callers = NAMES.map(|name| Process::start(name, folder.path()));
    for name in NAMES {
        let ready = folder.path().join(format!("{name} ready"));
        until("a caller", || ready.exists());
    }
    fs::write(folder.path().join("go"), "").unwrap();

    let mut collector = Collector::default();
    let mut openings = Vec::new();
    let mut wait = LONG;
    loop {
        match owner.arrivals.recv_timeout(wait) {
            Ok(arrival) => openings.extend(collector.add(arrival.request, arrival.at, false)),
            Err(RecvTimeoutError::Timeout) => {
                openings.extend(collector.take_due(Instant::now()));
                break;
            }
            Err(RecvTimeoutError::Disconnected) => panic!("the server has ended"),
        }
        let due = collector.due().unwrap();
        wait = due.saturating_duration_since(Instant::now());
    }
    let codes = callers.each_mut().map(Process::code);
    for opening in &mut openings {
        for file in &mut opening.request.files {
            *file = file.strip_prefix(folder.path()).unwrap().to_owned();
        }
    }
    let complete = codes == [Some(HANDED_OVER); 5] && openings.len() == 2;
    if !complete {
        eprintln!("another try after {codes:?} and {openings:?}");
    }
    complete.then_some(openings)
}

#[test]
fn five_files_of_five_processes_arrive_as_one_set() {
    let openings = (0..5).find_map(|_| open_five()).expect("one set of five");
    let [first, set] = &openings[..] else {
        unreachable!()
    };
    assert_eq!(first.request.files.len(), 1);
    assert!(!first.joins);
    assert!(set.joins);
    assert_eq!(set.request.files[0], first.request.files[0]);
    let mut files = set.request.files.clone();
    files.sort();
    assert_eq!(files, NAMES.map(PathBuf::from));
}

#[test]
fn a_killed_owner_frees_the_channel() {
    let folder = tempfile::tempdir().unwrap();
    let mut process = Process::start("owner", folder.path());
    until("the owner", || folder.path().join("owned").exists());
    assert!(own(folder.path()).is_none());
    process.0.kill().unwrap();
    process.0.wait().unwrap();
    let mut owner = None;
    until("the free channel", || {
        owner = own(folder.path());
        owner.is_some()
    });
}
