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
    run_with(&[], args)
}

fn run_with(
    variables: &[(&str, &str)],
    args: impl IntoIterator<Item = impl AsRef<OsStr>>,
) -> (Option<i32>, String) {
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
        .envs(variables.iter().copied())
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
        assert!(time("main") < time("window_ready"), "{timing}");
        assert!(time("first_present") <= time("sharp_present"), "{timing}");
    }
}

/// The first line holds the names of the columns, and each other one a mark with its times.
fn stages(text: &str) -> Vec<&str> {
    let lines = text.lines().skip_while(|line| !line.contains("median"));
    let names = lines.skip(1).filter_map(|line| line.split(' ').next());
    names.collect()
}

#[test]
fn a_start_is_measured_up_to_the_interface_and_the_thumbnails() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("pictures");
    fs::create_dir_all(&folder).unwrap();
    for name in ["a.jpg", "b.jpg", "c.png"] {
        fs::copy(Path::new(CORPUS).join(name), folder.join(name)).unwrap();
    }
    let data = dir.path().join("data");
    fs::create_dir_all(data.join("config")).unwrap();
    let start = folder.to_str().unwrap().replace('\\', "/");
    let settings = format!("[browser]\nstart = \"{start}\"\n");
    fs::write(data.join("config/settings.toml"), settings).unwrap();
    let measure = |file: Option<&Path>| {
        let mut args: Vec<&OsStr> = vec!["--bench-start".as_ref(), "--runs".as_ref(), "1".as_ref()];
        args.extend(["--data-dir".as_ref(), data.as_os_str()]);
        args.extend(file.map(Path::as_os_str));
        let (code, text) = run(args);
        assert_eq!(code, Some(0), "{text}");
        text
    };
    let text = measure(Some(&folder.join("a.jpg")));
    let names = stages(&text);
    for name in [
        "main",
        "claimed",
        "sharp_present",
        "shown",
        "interface_present",
    ] {
        assert!(names.contains(&name), "{name}: {text}");
    }
    let text = measure(None);
    let names = stages(&text);
    for name in ["listed", "grid_present", "thumbs_present"] {
        assert!(names.contains(&name), "{name}: {text}");
    }
    // An empty frame would hold up the one with the interface.
    let place = |wanted| names.iter().position(|name| *name == wanted);
    assert!(place("layers_ready") < place("first_present"), "{text}");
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

/// Opens a folder of pictures and quits after `rest`, from a thread as the system menu does.
#[cfg(feature = "automation")]
fn quit_a_folder(dir: &Path, rest: Duration, variables: &[(&str, &str)]) -> (Option<i32>, String) {
    let folder = dir.join("pictures");
    if !folder.exists() {
        fs::create_dir(&folder).unwrap();
        for number in 0..60 {
            let name = ["a.jpg", "b.jpg", "c.png"][number % 3];
            let copy = folder.join(format!("{number}-{name}"));
            fs::copy(Path::new(CORPUS).join(name), copy).unwrap();
        }
    }
    let before = format!("wait idle\nwait {}\n", rest.as_millis());
    quit(dir, &folder, &before, variables)
}

/// Plays a film that fills the window, without an end, and quits after some seconds.
#[cfg(feature = "automation")]
fn quit_a_film(dir: &Path, variables: &[(&str, &str)]) -> (Option<i32>, String) {
    const CLIP: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../crates/fm-video/tests/clip.mp4"
    );
    let film = dir.join("1.mp4");
    fs::copy(CLIP, &film).unwrap();
    let before = "run playback.loop_file\nexpect playback \"playing\"\nrun view.fit.fill\nwait 5000\n\
                  expect playback \"playing\"\n";
    quit(dir, &film, before, variables)
}

/// Opens `file`, takes the steps `before` and quits from a thread, as the system menu does.
#[cfg(feature = "automation")]
fn quit(
    dir: &Path,
    file: &Path,
    before: &str,
    variables: &[(&str, &str)],
) -> (Option<i32>, String) {
    let script = dir.join("quit.script");
    // The last step fails, so a program that ignores the command does not pass.
    let steps = format!("{before}send app.quit\nwait 20000\nexpect mode \"ended\"\n");
    fs::write(&script, steps).unwrap();
    let data = dir.join("data");
    run_with(
        variables,
        [
            file.as_os_str(),
            "--script".as_ref(),
            script.as_os_str(),
            "--data-dir".as_ref(),
            data.as_os_str(),
        ],
    )
}

/// When the process ended, in milliseconds after the command. The program prints it when
/// `FASTMEDIA_QUIT_LOG` is set.
#[cfg(feature = "automation")]
fn end_in(text: &str) -> Option<u64> {
    text.lines().find_map(|line| {
        let time = line.split_once("quit: end of the process at ")?.1;
        time.strip_suffix(" ms")?.parse().ok()
    })
}

/// The jobs that have libmpv ask for the tests that need it.
#[cfg(feature = "automation")]
fn has_films() -> bool {
    env::var("FM_VIDEO_TESTS").is_ok_and(|value| value == "required")
}

#[cfg(feature = "automation")]
#[test]
fn the_program_ends_after_a_folder_was_open() {
    let dir = tempfile::tempdir().unwrap();
    // While the thumbnails are made, and at rest.
    for rest in [0, 5000, 100, 6000, 1000, 7000] {
        let rest = Duration::from_millis(rest);
        let (code, text) = quit_a_folder(dir.path(), rest, &[("FASTMEDIA_QUIT_LOG", "1")]);
        assert_eq!(code, Some(0), "quit after {rest:?}: {text}");
        assert!(
            end_in(&text).is_some_and(|ms| ms < 4000),
            "after {rest:?}: {text}"
        );
    }
}

/// Each frame of a film that fills the window costs a processor without a GPU many milliseconds. Frames
/// that wait for the GPU would hold the window at the end.
#[cfg(feature = "automation")]
#[test]
fn the_program_ends_after_a_film_has_played() {
    if !has_films() {
        return;
    }
    for run in 0..3 {
        let dir = tempfile::tempdir().unwrap();
        let (code, text) = quit_a_film(dir.path(), &[("FASTMEDIA_QUIT_LOG", "1")]);
        assert_eq!(code, Some(0), "run {run}: {text}");
        assert!(
            end_in(&text).is_some_and(|ms| ms < 2000),
            "run {run}: {text}"
        );
    }
}

#[cfg(feature = "automation")]
#[test]
fn a_shutdown_that_hangs_after_a_film_is_ended() {
    if !has_films() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let (code, text) = quit_a_film(dir.path(), &[("FASTMEDIA_HANG_AT", "windows")]);
    assert_eq!(code, Some(70), "{text}");
    assert!(text.contains("at: windows"), "{text}");
}

#[cfg(feature = "automation")]
#[test]
fn a_shutdown_that_hangs_is_ended_and_logged() {
    let dir = tempfile::tempdir().unwrap();
    for stage in ["event loop", "windows", "end of the process"] {
        let rest = Duration::from_secs(1);
        // Thumbnails are still being stored when the process goes.
        let hang = [("FASTMEDIA_HANG_AT", stage)];
        let (code, text) = quit_a_folder(dir.path(), rest, &hang);
        assert_eq!(code, Some(70), "{stage}: {text}");
        let log = dir.path().join("data/logs/shutdown.log");
        let log = fs::read_to_string(log).unwrap();
        let last = log.lines().last().unwrap();
        assert!(last.ends_with(&format!("at: {stage}")), "{log}");
        assert!(text.contains(&format!("at: {stage}")), "{text}");
    }
    let (code, text) = quit_a_folder(dir.path(), Duration::from_secs(1), &[]);
    assert_eq!(code, Some(0), "{text}");
}

/// Three files that end the worker, hang in it or fill its memory, among good ones.
#[cfg(all(feature = "worker", debug_assertions))]
#[test]
fn a_file_that_ends_a_decoder_is_one_failed_thumbnail() {
    let worker = Path::new(PROGRAM).with_file_name(format!("fm-worker{}", env::consts::EXE_SUFFIX));
    assert!(worker.is_file(), "build it with --package fm-worker");
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("files");
    fs::create_dir(&folder).unwrap();
    for (place, word) in ["abort", "hang", "alloc", "overflow"].iter().enumerate() {
        let drawing = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"8\" height=\"8\"><!-- fastmedia-test:{word} --></svg>"
        );
        fs::write(folder.join(format!("{place}.svg")), drawing).unwrap();
    }
    let good = [
        "drawing.svg",
        "lossy.webp",
        "photo.jxl",
        "strips.tif",
        "a.jpg",
    ];
    for name in good {
        fs::copy(Path::new(CORPUS).join(name), folder.join(name)).unwrap();
    }
    let json = dir.path().join("times.json");
    let (code, text) = run([
        "--bench-thumbs".as_ref(),
        folder.as_os_str(),
        "--no-store".as_ref(),
        "--json".as_ref(),
        json.as_os_str(),
    ]);
    assert_eq!(code, Some(0), "{text}");
    let report: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(json).unwrap()).unwrap();
    let kinds = &report["runs"][0]["types"];
    for (kind, files, failed) in [("svg", 5, 4), ("webp", 1, 0), ("jxl", 1, 0), ("tif", 1, 0)] {
        assert_eq!(kinds[kind]["files"], files, "{kind}: {text}");
        assert_eq!(kinds[kind]["failed"], failed, "{kind}: {text}");
        let hops = &kinds[kind]["steps_ms"]["worker"]["files"];
        assert!(
            hops.as_u64().is_some_and(|count| count > 0),
            "{kind}: {text}"
        );
    }
    assert!(kinds["jpg"]["steps_ms"]["worker"].is_null(), "{text}");
}

#[cfg(windows)]
#[test]
fn the_manifest_is_linked_in() {
    let program = fs::read(PROGRAM).unwrap();
    assert!(program.windows(12).any(|bytes| bytes == b"permonitorv2"));
}
