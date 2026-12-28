//! Titles, numbers and lengths of the songs in the queue, read on a thread of its own.

use std::collections::HashMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};

use fm_meta::{Tags, read_tags};
use fm_video::Wake;

use crate::startup::spawn;

/// Where the questions go, and where the answers come from.
type Reader = (Sender<PathBuf>, Receiver<(PathBuf, Tags)>);

/// The thread starts with the first question and ends with the window.
#[derive(Default)]
pub(super) struct SongTags {
    /// `None` for a file that was asked for.
    known: HashMap<PathBuf, Option<Tags>>,
    thread: Option<Reader>,
}

impl SongTags {
    pub fn of(&self, file: &Path) -> Option<&Tags> {
        self.known.get(file)?.as_ref()
    }

    /// Asks for a file of this computer, once.
    pub fn ask(&mut self, file: &Path, wake: &Wake) {
        if self.known.contains_key(file) {
            return;
        }
        self.known.insert(file.to_owned(), None);
        let (questions, _) = self.thread.get_or_insert_with(|| start(wake.clone()));
        // Without a thread the names of the files stay.
        let _ = questions.send(file.to_owned());
    }

    /// Returns whether there is something new.
    pub fn poll(&mut self) -> bool {
        let Some((_, answers)) = &self.thread else {
            return false;
        };
        let mut is_new = false;
        for (file, tags) in answers.try_iter() {
            self.known.insert(file, Some(tags));
            is_new = true;
        }
        is_new
    }
}

fn start(wake: Wake) -> Reader {
    let (questions, asked) = channel::<PathBuf>();
    let (answer, answers) = channel();
    let started = spawn("song tags", move || {
        for path in asked {
            let tags = File::open(&path).and_then(|mut file| read_tags(&mut file));
            let tags = tags.unwrap_or_else(|error| {
                tracing::debug!(%error, "cannot read the tags of a song");
                Tags::default()
            });
            if answer.send((path, tags)).is_err() {
                return;
            }
            wake();
        }
    });
    if let Err(error) = started {
        tracing::warn!(%error, "cannot read the tags of songs");
    }
    (questions, answers)
}
