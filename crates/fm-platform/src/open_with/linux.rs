use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::bus::{Bus, Call, Values, file_uri};

/// The desktop starts the file manager for the first call.
const ANSWER: Duration = Duration::from_secs(20);
/// As long as the dialog may stay open.
const CHOICE: Duration = Duration::from_secs(15 * 60);
/// `xdg-open` can stay until the program ends, and its result means nothing then.
const FAILS_WITHIN: Duration = Duration::from_secs(10);

pub(super) fn reveal(path: &Path, inside: bool) -> io::Result<()> {
    if inside {
        return open(path);
    }
    let shown = show_item(path);
    let Err(error) = shown else { return Ok(()) };
    tracing::debug!(%error, "no file manager can select a file");
    open(path.parent().unwrap_or(path))
}

pub(super) fn open(path: &Path) -> io::Result<()> {
    let result = start("xdg-open", &[path.as_os_str()]);
    match result {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            start("gio", &[OsStr::new("open"), path.as_os_str()])
        }
        result => result,
    }
}

/// The portal of the desktop shows the dialog and starts the program.
pub(super) fn choose_program(path: &Path) -> io::Result<()> {
    let file = File::open(path)?;
    let mut bus = Bus::connect(ANSWER)?;
    let mut values = Values::default();
    // No window, the first file that goes with the message, and `ask` as the only option.
    values.text("").number(0).options(&[("ask", true)]);
    bus.call(&Call {
        to: "org.freedesktop.portal.Desktop",
        path: "/org/freedesktop/portal/desktop",
        interface: "org.freedesktop.portal.OpenURI",
        member: "OpenFile",
        signature: "sha{sv}",
        values,
        file: Some(&file),
    })?;
    // The dialog closes with the connection.
    match bus.signal("Response", CHOICE)? {
        0 | 1 => Ok(()),
        _ => Err(io::Error::other("the desktop has not opened the file")),
    }
}

pub(super) fn is_program_ending(_: &str) -> bool {
    false
}

fn show_item(path: &Path) -> io::Result<()> {
    let mut values = Values::default();
    values.texts(&[&file_uri(path)]).text("");
    Bus::connect(ANSWER)?.call(&Call {
        to: "org.freedesktop.FileManager1",
        path: "/org/freedesktop/FileManager1",
        interface: "org.freedesktop.FileManager1",
        member: "ShowItems",
        signature: "ass",
        values,
        file: None,
    })
}

fn start(program: &str, arguments: &[&OsStr]) -> io::Result<()> {
    let started = Instant::now();
    let status = Command::new(program)
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        // Ctrl+C in the terminal of FastMedia does not end the other program.
        .process_group(0)
        .status()?;
    if status.success() || started.elapsed() > FAILS_WITHIN {
        return Ok(());
    }
    Err(io::Error::other(format!("{program}: {status}")))
}
