//! Opens pictures with the program bundle, as Finder does.
#![cfg(all(target_os = "macos", feature = "automation"))]
#![allow(clippy::unwrap_used)] // Clippy spares only the test functions themselves.

use std::fs;
use std::path::Path;
use std::process::{Child, Command};
use std::thread;
use std::time::{Duration, Instant};

const PROGRAM: &str = env!("CARGO_BIN_EXE_fastmedia");
const CORPUS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../corpus");
const LIST: &str = include_str!("../../../packaging/macos/Info.plist");
/// The script gives up long before this.
const TIMEOUT: Duration = Duration::from_secs(90);

/// Ends the program when the test fails. `open` is not its parent.
struct Opened<'a>(Child, &'a Path);

impl Drop for Opened<'_> {
    fn drop(&mut self) {
        let _ = Command::new("pkill")
            .arg("-9")
            .arg("-f")
            .arg(self.1)
            .status();
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn a_picture_opened_with_the_bundle_is_shown() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().canonicalize().unwrap();
    let app = root.join("FastMedia.app");
    let program = app.join("Contents/MacOS/fastmedia");
    fs::create_dir_all(program.parent().unwrap()).unwrap();
    fs::copy(PROGRAM, &program).unwrap();
    let list = LIST
        .replace("@VERSION@", "0.1.0")
        .replace("@MIN_MACOS@", "11.0");
    // The system may know the installed program by the other name.
    let list = list.replace("udaysinh-git.FastMedia", "udaysinh-git.FastMedia.test");
    fs::write(app.join("Contents/Info.plist"), list).unwrap();
    let signed = Command::new("codesign")
        .args(["--force", "--sign", "-"])
        .arg(&app)
        .status();
    assert!(signed.unwrap().success());

    let pictures = root.join("pictures");
    fs::create_dir(&pictures).unwrap();
    fs::copy(Path::new(CORPUS).join("a.jpg"), pictures.join("1.jpg")).unwrap();
    fs::copy(
        Path::new(CORPUS).join("b.jpg"),
        pictures.join("Schön 2.jpg"),
    )
    .unwrap();
    let shot = root.join("shown.png");
    let script = root.join("script");
    // The picture is saved only when the lines before hold.
    let steps = format!(
        "expect name \"Schön 2.jpg\"\nexpect counter \"2 / 2\"\nwait idle\nshot {}\n",
        shot.display()
    );
    fs::write(&script, steps).unwrap();

    let errors = root.join("errors.txt");
    let child = Command::new("open")
        .args(["-n", "-W", "--stderr"])
        .arg(&errors)
        .arg("-a")
        .arg(&app)
        .arg(pictures.join("Schön 2.jpg"))
        .args(["--args", "--data-dir"])
        .arg(root.join("data"))
        .arg("--script")
        .arg(&script)
        .spawn()
        .unwrap();
    let mut opened = Opened(child, &program);
    let begun = Instant::now();
    while opened.0.try_wait().unwrap().is_none() && begun.elapsed() < TIMEOUT {
        thread::sleep(Duration::from_millis(20));
    }
    let errors = fs::read_to_string(errors).unwrap_or_default();
    assert!(shot.exists(), "the picture is not shown: {errors}");
}
