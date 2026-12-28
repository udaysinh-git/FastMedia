//! Files on the clipboard of the system, as the file manager puts and reads them. Texts go through
//! egui.

use std::io;
use std::path::PathBuf;

/// Files that wait to be pasted.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Files {
    /// Absolute paths.
    pub paths: Vec<PathBuf>,
    /// Pasting moves them.
    pub cut: bool,
}

/// Replaces what is on the clipboard. Call it on the thread of the event loop.
pub fn put(_files: &Files) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

/// The files that this or another program has put there. `Ok(None)` when it holds something else.
pub fn take() -> io::Result<Option<Files>> {
    Ok(None)
}
