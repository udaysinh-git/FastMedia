//! Whether a chosen folder or file is still there. A sleeping disk or a server can take seconds to
//! answer, so a thread asks.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use crate::startup::spawn;

/// Asks once for each path as long as the page is open.
#[derive(Default)]
pub(super) struct Gone(Arc<Mutex<HashMap<String, bool>>>);

impl Gone {
    /// True once nothing was found there. `wake` runs then, from another thread.
    pub fn is_gone(&self, path: &str, wake: impl FnOnce() + Send + 'static) -> bool {
        let mut known = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(gone) = known.get(path) {
            return *gone;
        }
        known.insert(path.to_owned(), false);
        if path.is_empty() {
            return false;
        }
        let (known, path) = (Arc::clone(&self.0), path.to_owned());
        let started = spawn("chosen folder", move || {
            // One that may not be read is there.
            if matches!(Path::new(&path).try_exists(), Ok(false)) {
                let mut known = known.lock().unwrap_or_else(PoisonError::into_inner);
                known.insert(path, true);
                drop(known);
                wake();
            }
        });
        if let Err(error) = started {
            tracing::warn!(%error, "cannot look for a chosen folder");
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;
    use std::time::Duration;

    use super::*;

    #[test]
    fn a_folder_that_was_removed_is_noticed() {
        let folder = tempfile::tempdir().unwrap();
        let there = folder.path().to_string_lossy().into_owned();
        let missing = folder.path().join("no").to_string_lossy().into_owned();
        let gone = Gone::default();
        let (done, answer) = channel();
        assert!(!gone.is_gone(&missing, move || done.send(()).unwrap()));
        answer.recv_timeout(Duration::from_secs(30)).unwrap();
        assert!(gone.is_gone(&missing, || {}));
        assert!(!gone.is_gone(&there, || {}));
        assert!(!gone.is_gone("", || {}));
    }
}
