//! Starts the program as a user would.

use std::env;
use std::fs;
use std::path::Path;
use std::process::{Command, Output};

const PROGRAM: &str = env!("CARGO_BIN_EXE_fastmedia");
const CORPUS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../corpus");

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
fn pictures_open_and_all_marks_are_set() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["a.jpg", "b.jpg", "c.png"] {
        let file = dir.path().join(name).with_extension("json");
        let output = fastmedia()
            .arg(Path::new(CORPUS).join(name))
            .args(["--exit-after-first-frame", "--timing-json"])
            .arg(&file)
            .output()
            .unwrap();
        assert!(output.status.success(), "{name}: {}", describe(&output));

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
        let output = fastmedia()
            .arg("--exit-after-first-frame")
            .arg(&file)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1), "{}", describe(&output));
        let name = file.file_name().unwrap().to_str().unwrap();
        assert!(describe(&output).contains(name), "{}", describe(&output));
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
