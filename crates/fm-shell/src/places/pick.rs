//! Files and folders that the user opens from inside the program: with the dialog of the system, or
//! by dropping them on a window.

#[cfg(feature = "video")]
use std::path::Path;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use fm_ui::t;
use rfd::{AsyncFileDialog, FileHandle};

use super::wake;
use crate::dialog::file_dialog;
use crate::startup::spawn;

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Picked {
    Folder(PathBuf),
    Files(Vec<PathBuf>),
}

/// What a worker has found for one window.
#[derive(Clone, Default)]
pub(crate) struct Picks {
    done: Arc<Mutex<Vec<Picked>>>,
    /// One dialog at a time.
    asks: Arc<AtomicBool>,
}

/// Files with subtitles, as mpv reads them.
#[cfg(feature = "video")]
const SUBTITLES: [&str; 10] = [
    "srt", "ass", "ssa", "vtt", "sub", "idx", "sup", "smi", "mks", "ttml",
];

#[cfg(feature = "video")]
pub(crate) fn is_subtitle(file: &Path) -> bool {
    let extension = file.extension().and_then(|extension| extension.to_str());
    extension.is_some_and(|name| SUBTITLES.iter().any(|one| name.eq_ignore_ascii_case(one)))
}

/// One file for a field of a dialog.
#[derive(Clone, Default)]
pub(crate) struct PickedFile(Arc<Mutex<Option<PathBuf>>>);

impl PickedFile {
    /// Shows the dialog of the system, in the usual folder of SSH keys when there is one.
    pub fn ask_for_key(&self) {
        let mut dialog = file_dialog().set_title(t!("places-key-file"));
        if let Some(home) = std::env::home_dir() {
            dialog = dialog.set_directory(home.join(".ssh"));
        }
        self.ask(dialog);
    }

    /// Shows the dialog of the system for a subtitle file.
    #[cfg(feature = "video")]
    pub fn ask_for_subtitle(&self, start: Option<&Path>) {
        let mut dialog = file_dialog()
            .set_title(t!("cmd-playback-load-subtitle"))
            .add_filter(t!("playback-subtitles"), &SUBTITLES);
        if let Some(start) = start {
            dialog = dialog.set_directory(start);
        }
        self.ask(dialog);
    }

    fn ask(&self, dialog: AsyncFileDialog) {
        let answer = dialog.pick_file();
        let to = Arc::clone(&self.0);
        let started = spawn("file dialog", move || {
            if let Some(file) = pollster::block_on(answer) {
                let mut to = to.lock().unwrap_or_else(PoisonError::into_inner);
                *to = Some(file.path().to_owned());
                drop(to);
                wake();
            }
        });
        if let Err(error) = started {
            tracing::error!(%error, "cannot wait for the file dialog");
        }
    }

    pub fn take(&self) -> Option<PathBuf> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take()
    }
}

type Answer = Pin<Box<dyn Future<Output = Vec<FileHandle>> + Send>>;

impl Picks {
    /// Shows the dialog of the system. macOS wants that on the interface thread, which does not
    /// wait for the answer.
    pub fn ask(&self, folder: bool, start: Option<PathBuf>) {
        if self.asks.swap(true, Ordering::AcqRel) {
            return;
        }
        let title = if folder {
            t!("cmd-app-open-folder")
        } else {
            t!("cmd-app-open")
        };
        let mut dialog = file_dialog().set_title(title);
        if let Some(start) = start {
            dialog = dialog.set_directory(start);
        }
        let answer: Answer = if folder {
            let answer = dialog.pick_folder();
            Box::pin(async move { answer.await.into_iter().collect() })
        } else {
            let answer = dialog.pick_files();
            Box::pin(async move { answer.await.unwrap_or_default() })
        };
        let picks = self.clone();
        let started = spawn("file dialog", move || {
            let files = pollster::block_on(answer);
            picks.asks.store(false, Ordering::Release);
            picks.add(files.iter().map(|file| file.path().to_owned()).collect());
        });
        if let Err(error) = started {
            self.asks.store(false, Ordering::Release);
            tracing::error!(%error, "cannot wait for the file dialog");
        }
    }

    /// Finds out what the paths are, on a thread of its own.
    pub fn look(&self, paths: Vec<PathBuf>) {
        let picks = self.clone();
        if let Err(error) = spawn("open", move || picks.add(paths)) {
            tracing::error!(%error, "cannot open the files");
        }
    }

    fn add(&self, paths: Vec<PathBuf>) {
        if let Some(picked) = sort_out(paths) {
            let mut done = self.done.lock().unwrap_or_else(PoisonError::into_inner);
            done.push(picked);
            drop(done);
            wake();
        }
    }

    pub fn has_some(&self) -> bool {
        let done = self.done.lock().unwrap_or_else(PoisonError::into_inner);
        !done.is_empty()
    }

    pub fn take(&self) -> Vec<Picked> {
        std::mem::take(&mut *self.done.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// Files win over folders, and of several folders the first one opens.
fn sort_out(paths: Vec<PathBuf>) -> Option<Picked> {
    let paths = paths.into_iter();
    let absolute = paths.map(|path| std::path::absolute(&path).unwrap_or(path));
    let (folders, files): (Vec<_>, Vec<_>) = absolute.partition(|path| path.is_dir());
    if files.is_empty() {
        folders.into_iter().next().map(Picked::Folder)
    } else {
        Some(Picked::Files(files))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_win_over_folders() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("a.jpg");
        std::fs::write(&file, b"").unwrap();
        let at = folder.path().to_owned();
        let both = vec![at.clone(), file.clone()];
        assert_eq!(sort_out(both), Some(Picked::Files(vec![file])));
        assert_eq!(sort_out(vec![at.clone()]), Some(Picked::Folder(at)));
        assert_eq!(sort_out(Vec::new()), None);
    }
}
