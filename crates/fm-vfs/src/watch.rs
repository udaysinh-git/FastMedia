//! Tells when something in a folder has changed.

use fm_core::Location;

/// Watches the folders of the open sets. The engine has one, on its own thread.
pub struct Watcher {}

impl Watcher {
    /// `tell` gets the folders with changes, from any thread. The engine then lists them again.
    pub fn new(_tell: impl Fn(Vec<Location>) + Send + Sync + 'static) -> Self {
        Self {}
    }

    /// Replaces all folders that are watched. Empty stops watching. Must not wait for a disk for
    /// long, since the scheduler calls it.
    pub fn watch(&mut self, _folders: &[Location]) {}
}
