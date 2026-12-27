//! Starts the program as a user would.

use std::env;
use std::fs;
use std::process::{Command, Output};

const PROGRAM: &str = env!("CARGO_BIN_EXE_fastmedia");

/// A virtual screen stands in on Linux when there is none.
fn fastmedia() -> Command {
    let no_display = ["DISPLAY", "WAYLAND_DISPLAY"]
        .iter()
        .all(|v| env::var_os(v).is_none());
    if cfg!(target_os = "linux") && no_display {
        let mut command = Command::new("xvfb-run");
        command.args(["-a", PROGRAM]);
        command
    } else {
        Command::new(PROGRAM)
    }
}

/// `xvfb-run` sends the errors of the program to its own standard output.
fn describe(output: &Output) -> String {
    format!(
        "{}: {}{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    )
}

#[test]
fn one_frame_then_exit() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("timing.json");
    let output = fastmedia()
        .args(["a.jpg", "--exit-after-first-frame", "--timing-json"])
        .arg(&file)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", describe(&output));

    let timing: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(file).unwrap()).unwrap();
    assert_eq!(timing["t0"], 0.0);
    assert!(timing["first_present"].as_f64().unwrap() > 0.0, "{timing}");
    for mark in ["file_read", "preview_ready", "fit_ready", "device_ready"] {
        assert!(timing.get(mark).is_some(), "{mark} is missing");
    }
}

#[test]
fn a_timing_file_that_cannot_be_written_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let output = fastmedia()
        .args(["--exit-after-first-frame", "--timing-json"])
        .arg(dir.path().join("missing").join("timing.json"))
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1), "{}", describe(&output));
}

#[test]
fn an_unknown_option_is_refused() {
    let output = Command::new(PROGRAM)
        .arg("--no-such-option")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2), "{}", describe(&output));
}

#[cfg(windows)]
#[test]
fn the_manifest_is_linked_in() {
    let program = fs::read(PROGRAM).unwrap();
    assert!(program.windows(12).any(|bytes| bytes == b"permonitorv2"));
}
