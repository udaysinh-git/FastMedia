//! The rclone of the user, with the configuration that `.github/copyparty.sh` writes.
#![cfg(feature = "copyparty")]
#![allow(clippy::unwrap_used)] // Clippy spares only the test functions themselves.

mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};
use std::{env, fs};

use fm_config::{Connection, Paths, Protocol};
use fm_core::{Cause, VPath, VfsErrorKind};
use fm_net::Net;
use fm_vfs::Storage;
use tempfile::TempDir;

use common::{limited, setting};

const HOLD: &str = "FM_TEST_HOLD_RCLONE";

/// A net whose settings name a program.
fn net(folder: &Path, program: &Path) -> Net {
    let paths = Paths::resolve(Some(folder.to_owned()));
    fs::create_dir_all(&paths.config).unwrap();
    let text = format!("[remote]\nrclone_path = '{}'\n", program.display());
    fs::write(paths.config.join("settings.toml"), text).unwrap();
    Net::new(paths)
}

/// Our own copy, so that its processes can be told from others.
fn copy() -> Option<(TempDir, PathBuf)> {
    let program = PathBuf::from(setting("FM_TEST_RCLONE")?);
    let folder = tempfile::tempdir().unwrap();
    let name = format!(
        "rc{}{}",
        folder.path().file_name()?.to_str()?.replace('.', ""),
        env::consts::EXE_SUFFIX
    );
    let own = folder.path().join(name);
    fs::copy(program, &own).unwrap();
    Some((folder, own))
}

fn runs(program: &Path) -> bool {
    let name = program.file_name().unwrap().to_str().unwrap();
    let output = if cfg!(windows) {
        let filter = format!("IMAGENAME eq {name}");
        Command::new("tasklist").args(["/FI", &filter]).output()
    } else {
        Command::new("ps").args(["-Ao", "args"]).output()
    };
    String::from_utf8_lossy(&output.unwrap().stdout).contains(name)
}

fn ends(program: &Path) {
    let begun = Instant::now();
    while runs(program) {
        assert!(begun.elapsed() < Duration::from_secs(10), "it still runs");
        thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn remotes_are_listed_and_a_locked_film_is_read_in_pieces() {
    let Some((folder, program)) = copy() else {
        return;
    };
    let net = net(folder.path(), &program);
    let connection = Connection::new(Protocol::Rclone, "rclone");
    let root = VPath::remote("/");
    let mut names = net.test(&connection, None, &root, &limited()).unwrap();
    names.sort();
    assert_eq!(names, ["locked", "plain"]);

    let storage = net.open(&connection).unwrap();
    let film = VPath::remote("/locked/films/long.mp4");
    let original = Path::new(env!("CARGO_MANIFEST_DIR")).join("../fm-video/tests/long.mp4");
    let original = fs::read(original).unwrap();
    let file = storage.open_ranged(&film, None, &limited()).unwrap();
    assert_eq!(file.len(), Some(original.len() as u64));
    for at in [original.len() - 5_000, 70_000, 0] {
        let mut some = [0; 1_000];
        assert_eq!(
            file.read_at(at as u64, &mut some, &limited()).unwrap(),
            1_000
        );
        assert!(some == original[at..at + 1_000]);
    }
    let missing = VPath::remote("/plain/none");
    let error = net
        .test(&connection, None, &missing, &limited())
        .unwrap_err();
    assert_eq!(error.kind, VfsErrorKind::NotFound);
    assert!(runs(&program));
    drop((file, storage));
    ends(&program);
}

#[test]
fn a_missing_program_is_named() {
    let folder = tempfile::tempdir().unwrap();
    let net = net(folder.path(), &folder.path().join("none"));
    let connection = Connection::new(Protocol::Rclone, "rclone");
    let error = net.test(&connection, None, &VPath::remote("/"), &limited());
    assert_eq!(Cause::of(&error.unwrap_err()), Some(&Cause::NoRclone));
}

/// Runs in a process of its own, which the next test kills.
#[test]
fn holds_the_program() {
    let Some(program) = env::var_os(HOLD).map(PathBuf::from) else {
        return;
    };
    let net = net(program.parent().unwrap(), &program);
    let connection = Connection::new(Protocol::Rclone, "rclone");
    let storage = net.open(&connection).unwrap();
    storage.stat(&VPath::remote("/plain"), &limited()).unwrap();
    fs::write(program.with_extension("ready"), "").unwrap();
    thread::sleep(Duration::from_secs(60));
    drop(storage);
}

#[test]
fn the_program_ends_when_ours_is_killed() {
    let Some((_folder, program)) = copy() else {
        return;
    };
    let mut ours = Command::new(env::current_exe().unwrap())
        .args(["--exact", "holds_the_program"])
        .env(HOLD, &program)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let begun = Instant::now();
    while !program.with_extension("ready").exists() {
        assert!(
            begun.elapsed() < Duration::from_secs(30),
            "it does not start"
        );
        thread::sleep(Duration::from_millis(100));
    }
    assert!(runs(&program));
    ours.kill().unwrap();
    ours.wait().unwrap();
    ends(&program);
}
