//! Files in other programs: the file manager, the usual program of a file, and a list to choose from.
//!
//! These calls can wait for the system, so they do not belong on the thread of the event loop.

use std::io;
use std::path::Path;

/// Opens the file manager with this file selected. A folder is opened itself when `inside` is true.
pub fn reveal(_path: &Path, _inside: bool) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

/// Opens a file in the program that the system has for it. Refuses everything that
/// [`is_program`] knows.
pub fn open(_path: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

/// Shows the dialog of the system in which the user chooses a program.
pub fn choose_program(_path: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

/// Programs, scripts and links to them. They are shown in the file manager and never run.
pub fn is_program(_path: &Path) -> bool {
    true
}
