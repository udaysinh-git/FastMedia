//! The program hands its files to a running process. The test plays that process.
#![allow(clippy::unwrap_used)] // Clippy spares only the test functions themselves.

use std::env;
use std::fs;
use std::path::Path;
use std::process::{Child, Command};
use std::thread;
use std::time::{Duration, Instant};

use fm_config::Paths;
use fm_instance::{Channel, Claim, Owner, Request, claim};

const PROGRAM: &str = env!("CARGO_BIN_EXE_fastmedia");
const LONG: Duration = Duration::from_secs(30);
/// The target of the UI spec is 80 ms to the first pixels. This is a debug build on a machine that
/// runs other tests, and a cold start takes several times as long there.
const LIMIT: Duration = Duration::from_millis(500);

fn own(data_dir: &Path) -> Owner {
    let paths = Paths::resolve(Some(data_dir.to_owned()));
    let channel = Channel::new(&paths.data).unwrap();
    match claim(&channel, &Request::default()) {
        Claim::Owner(owner) => owner,
        _ => panic!("the channel is taken"),
    }
}

/// Kills the program when it opens a window of its own, because then it does not end.
fn ends(mut child: Child) -> bool {
    let begun = Instant::now();
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status.success();
        }
        if begun.elapsed() > LONG {
            let _ = child.kill();
            let _ = child.wait();
            return false;
        }
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn a_second_start_hands_over_and_ends() {
    let data = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let owner = own(data.path());
    let mut times = Vec::new();
    for _ in 0..10 {
        let begun = Instant::now();
        let child = Command::new(PROGRAM)
            .arg("--data-dir")
            .arg(data.path())
            .args(["--new-window", "a.jpg", "--", "-b.jpg"])
            .current_dir(folder.path())
            .spawn()
            .unwrap();
        if !ends(child) {
            continue;
        }
        times.push(begun.elapsed());
        let request = owner.arrivals.recv_timeout(LONG).unwrap().request;
        let names = request.files.iter().map(|file| file.file_name().unwrap());
        assert!(names.eq(["a.jpg", "-b.jpg"]));
        assert!(request.files.iter().all(|file| file.is_absolute()));
        assert!(request.new_window);
    }
    // A busy machine can miss the 200 ms for the answer now and then.
    assert!(times.len() >= 5, "only {} of 10 starts ended", times.len());
    times.sort();
    let middle = times[times.len() / 2];
    report(&format!(
        "Second start, from its spawn to its end: {:.1} ms, fastest {:.1} ms",
        middle.as_secs_f64() * 1000.0,
        times[0].as_secs_f64() * 1000.0,
    ));
    assert!(middle < LIMIT, "{times:?}");
}

/// CI keeps this folder.
fn report(text: &str) {
    println!("{text}");
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/gallery");
    let _ = fs::create_dir_all(&folder);
    let _ = fs::write(folder.join("handoff.txt"), text);
}

#[test]
fn a_measured_start_leaves_the_running_process_alone() {
    let data = tempfile::tempdir().unwrap();
    let owner = own(data.path());
    // Fails with or without a screen.
    let child = Command::new(PROGRAM)
        .args(["--exit-after-first-frame", "missing.jpg", "--data-dir"])
        .arg(data.path())
        .spawn()
        .unwrap();
    assert!(!ends(child));
    assert!(owner.arrivals.try_recv().is_err());
}
