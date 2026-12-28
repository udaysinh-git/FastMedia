//! Reads the settings again after another program has changed their file. A window that gets the
//! focus is the moment to look, since the user comes back from the editor then.

use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use fm_config::{Paths, Settings};

use crate::startup::{Mailbox, Message, spawn};

pub(crate) struct Reload {
    paths: Paths,
    /// Of the file that was read last.
    changed: Mutex<Option<SystemTime>>,
}

impl Reload {
    /// Make it before the settings are read for the first time.
    pub fn new(paths: &Paths) -> Self {
        Self {
            paths: paths.clone(),
            changed: Mutex::new(changed(paths)),
        }
    }

    /// Sends [`Message::Settings`] when the file is another one than last time.
    pub fn look(self: &Arc<Self>, mailbox: &Arc<Mailbox>) {
        let (this, mailbox) = (Arc::clone(self), Arc::clone(mailbox));
        let look = move || {
            let now = changed(&this.paths);
            let mut last = this.changed.lock().unwrap_or_else(PoisonError::into_inner);
            // An editor may have taken the file away for a moment.
            if now.is_none() || now == *last {
                return;
            }
            *last = now;
            let (settings, problems) = Settings::load(&this.paths);
            mailbox.send(Message::Settings(Box::new(settings), problems));
        };
        if let Err(error) = spawn("settings", look) {
            tracing::warn!(%error, "cannot look at the settings");
        }
    }
}

fn changed(paths: &Paths) -> Option<SystemTime> {
    let file: PathBuf = paths.config.join("settings.toml");
    fs::metadata(file).and_then(|file| file.modified()).ok()
}
