//! What the program keeps from one run to the next: `state.toml`, in memory for all windows and on
//! the disk.

use std::path::PathBuf;
use std::sync::{Condvar, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use fm_config::{Paths, Settings, State};

use crate::startup::spawn;

#[derive(Default)]
struct Kept {
    state: State,
    /// `None` until the file is read. Nothing is written before that, and never in a test.
    paths: Option<Paths>,
    /// Newer than the file.
    changed: bool,
    is_saving: bool,
    /// Changes of `settings.toml` that are not written yet.
    settings: usize,
}

static KEPT: LazyLock<(Mutex<Kept>, Condvar)> = LazyLock::new(Default::default);

fn kept() -> MutexGuard<'static, Kept> {
    KEPT.0.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Reads the file. Not on the interface thread.
pub(crate) fn load(paths: &Paths) {
    let state = State::load(paths);
    let mut all = kept();
    all.state = state;
    all.paths = Some(paths.clone());
}

/// Whether the file was read.
pub(crate) fn is_loaded() -> bool {
    kept().paths.is_some()
}

/// Where the program keeps files of its own. `None` until the folders are known.
pub(crate) fn data_folder() -> Option<PathBuf> {
    kept().paths.as_ref().map(|paths| paths.data.clone())
}

/// Changes one setting in `settings.toml`, on a thread of its own. The caller changes what the
/// windows have in memory.
pub(crate) fn set(change: impl FnOnce(&mut Settings) + Send + 'static) {
    static ONE: Mutex<()> = Mutex::new(());
    let mut all = kept();
    let Some(paths) = all.paths.clone() else {
        return;
    };
    all.settings += 1;
    drop(all);
    let done = || {
        kept().settings -= 1;
        KEPT.1.notify_all();
    };
    let write = move || {
        let one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
        let (mut settings, _) = Settings::load(&paths);
        change(&mut settings);
        if let Err(error) = settings.save(&paths) {
            tracing::warn!(%error, "cannot save a setting");
        }
        drop(one);
        done();
    };
    if let Err(error) = spawn("settings", write) {
        done();
        tracing::warn!(%error, "cannot save a setting");
    }
}

/// Looks at the state. Do not call this module again inside `look`.
pub(crate) fn read<T>(look: impl FnOnce(&State) -> T) -> T {
    look(&kept().state)
}

/// Changes the state for all windows and writes it on a thread of its own. Changes that follow each
/// other quickly are written once.
pub(crate) fn change(change: impl FnOnce(&mut State)) {
    let mut all = kept();
    change(&mut all.state);
    all.changed = true;
    if all.paths.is_none() || std::mem::replace(&mut all.is_saving, true) {
        return;
    }
    drop(all);
    if let Err(error) = spawn("state", save) {
        kept().is_saving = false;
        tracing::warn!(%error, "cannot save the state");
    }
}

fn save() {
    loop {
        let mut all = kept();
        let paths = all.paths.clone();
        let Some(paths) = paths.filter(|_| std::mem::take(&mut all.changed)) else {
            all.is_saving = false;
            KEPT.1.notify_all();
            return;
        };
        let state = all.state.clone();
        drop(all);
        if let Err(error) = state.save(&paths) {
            tracing::warn!(%error, "cannot save the state");
        }
    }
}

/// Waits for the last change to be written, at the end of the program.
pub(crate) fn finish(patience: Duration) {
    let waits = |all: &mut Kept| all.is_saving || all.settings > 0;
    drop(KEPT.1.wait_timeout_while(kept(), patience, waits));
}
