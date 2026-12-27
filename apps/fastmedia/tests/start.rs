//! Starts the program as a user would.
#![allow(clippy::unwrap_used)] // Clippy spares only the test functions themselves.

use std::env;
use std::ffi::OsStr;
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const PROGRAM: &str = env!("CARGO_BIN_EXE_fastmedia");
const CORPUS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../corpus");

const TIMEOUT: Duration = Duration::from_secs(120);

/// Runs the program to its end. A virtual screen stands in on Linux when there is none.
fn run(args: impl IntoIterator<Item = impl AsRef<OsStr>>) -> (Option<i32>, String) {
    let no_display = ["DISPLAY", "WAYLAND_DISPLAY"]
        .iter()
        .all(|v| env::var_os(v).is_none());
    let is_virtual = cfg!(target_os = "linux") && no_display;
    let mut command = Command::new(if is_virtual { "xvfb-run" } else { PROGRAM });
    if is_virtual {
        // `xvfb-run` can fail after a program that did not, so the shell tells the exit code.
        let script = "timeout 100 \"$@\" 2>&1; echo \"code=$?\"";
        command.args(["-a", "sh", "-c", script, "sh", PROGRAM]);
    }
    let mut child = command
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let begun = Instant::now();
    while child.try_wait().unwrap().is_none() {
        if begun.elapsed() > TIMEOUT {
            let _ = child.kill();
            panic!("the program does not end");
        }
        thread::sleep(Duration::from_millis(5));
    }
    let output = child.wait_with_output().unwrap();
    let text = [output.stdout, output.stderr].concat();
    let text = String::from_utf8_lossy(&text).into_owned();
    let code = if is_virtual {
        let code = text.lines().find_map(|line| line.strip_prefix("code="));
        code.and_then(|code| code.parse().ok())
    } else {
        output.status.code()
    };
    (code, text)
}

#[test]
fn pictures_open_and_all_marks_are_set() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["a.jpg", "b.jpg", "c.png"] {
        let file = dir.path().join(name).with_extension("json");
        let picture = Path::new(CORPUS).join(name);
        let (code, text) = run([
            picture.as_os_str(),
            "--exit-after-first-frame".as_ref(),
            "--timing-json".as_ref(),
            file.as_os_str(),
        ]);
        assert_eq!(code, Some(0), "{name}: {text}");

        let timing: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(file).unwrap()).unwrap();
        assert_eq!(timing["t0"], 0.0);
        let time = |mark: &str| {
            let time = timing[mark].as_f64();
            time.unwrap_or_else(|| panic!("{name}: {mark} is not set in {timing}"))
        };
        assert!(time("file_read") <= time("preview_ready"), "{timing}");
        assert!(time("preview_ready") <= time("fit_ready"), "{timing}");
        assert!(time("preview_ready") < time("first_present"), "{timing}");
        assert!(time("device_ready") < time("first_present"), "{timing}");
    }
}

#[test]
fn a_file_that_does_not_open_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let text = dir.path().join("text.jpg");
    fs::write(&text, "no picture").unwrap();
    for file in [text, dir.path().join("missing.jpg")] {
        let (code, text) = run(["--exit-after-first-frame".as_ref(), file.as_os_str()]);
        assert_eq!(code, Some(1), "{text}");
        let name = file.file_name().unwrap().to_str().unwrap();
        assert!(text.contains(name), "{text}");
    }
}

#[test]
fn a_timing_file_that_cannot_be_written_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("missing").join("timing.json");
    let (code, text) = run([
        "--exit-after-first-frame".as_ref(),
        "--timing-json".as_ref(),
        file.as_os_str(),
    ]);
    assert_eq!(code, Some(1), "{text}");
}

#[test]
fn an_unknown_option_is_refused() {
    let (code, text) = run(["--no-such-option"]);
    assert_eq!(code, Some(2), "{text}");
}

#[cfg(windows)]
#[test]
fn the_manifest_is_linked_in() {
    let program = fs::read(PROGRAM).unwrap();
    assert!(program.windows(12).any(|bytes| bytes == b"permonitorv2"));
}
