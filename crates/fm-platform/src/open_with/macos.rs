use std::ffi::OsStr;
use std::io;
use std::path::Path;
use std::process::{Command, Stdio};

pub(super) fn reveal(path: &Path, inside: bool) -> io::Result<()> {
    if inside {
        run_open([path])
    } else {
        run_open([OsStr::new("-R"), path.as_os_str()])
    }
}

pub(super) fn open(path: &Path) -> io::Result<()> {
    run_open([path])
}

pub(super) fn open_page(address: &str) -> io::Result<()> {
    run_open([address])
}

/// The system has no dialog that opens a file, but one that chooses a program.
pub(super) fn choose_program(path: &Path) -> io::Result<()> {
    let answer = Command::new("/usr/bin/osascript")
        .args(["-e", "activate"])
        .args(["-e", "POSIX path of (choose application as alias)"])
        .stdin(Stdio::null())
        .output()?;
    if !answer.status.success() {
        let error = String::from_utf8_lossy(&answer.stderr);
        // The user has closed the dialog.
        if error.contains("-128") {
            return Ok(());
        }
        return Err(io::Error::other(error.trim().to_owned()));
    }
    let program = String::from_utf8_lossy(&answer.stdout);
    let program = program.trim_end_matches('\n');
    run_open([OsStr::new("-a"), OsStr::new(program), path.as_os_str()])
}

pub(super) fn is_program_ending(_: &str) -> bool {
    false
}

fn run_open(arguments: impl IntoIterator<Item = impl AsRef<OsStr>>) -> io::Result<()> {
    let mut command = Command::new("/usr/bin/open");
    let done = command.args(arguments).stdin(Stdio::null()).output()?;
    if done.status.success() {
        return Ok(());
    }
    let error = String::from_utf8_lossy(&done.stderr);
    Err(io::Error::other(error.trim().to_owned()))
}
