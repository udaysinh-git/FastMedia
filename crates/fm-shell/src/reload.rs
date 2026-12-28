//! The settings while the program runs: what the settings page changes is in use at once and goes
//! to the file a moment later, and what another program has changed in the file is read again. A
//! window that gets the focus is the moment to look, since the user comes back from the editor then.

use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use fm_config::{Keys, Paths, Setting, SettingValue, Settings};

use crate::startup::{Mailbox, Message, spawn};

/// From a change to the file, so that a slider writes once.
const WRITE_AFTER: Duration = Duration::from_millis(500);

pub(crate) struct Reload {
    paths: Paths,
    book: Mutex<Book>,
    /// Held while `keys.toml` is written.
    keys: Mutex<KeyFile>,
    /// The keys of the user that are not in the file yet.
    new_keys: Mutex<Option<Keys>>,
    /// For the end of the program, and for the end of a write.
    news: Condvar,
}

#[derive(Default)]
struct KeyFile {
    written: Keys,
    /// Of the file that was read or written last.
    changed: Option<SystemTime>,
}

#[derive(Default)]
struct Book {
    settings: Settings,
    /// Of the file that was read or written last.
    changed: Option<SystemTime>,
    /// Keys whose values are newer than the file.
    waiting: Vec<&'static str>,
    is_saving: bool,
    is_ending: bool,
}

impl Reload {
    /// Make it before the settings are read for the first time.
    pub fn new(paths: &Paths) -> Self {
        let book = Book {
            changed: changed(paths),
            ..Book::default()
        };
        Self {
            paths: paths.clone(),
            book: Mutex::new(book),
            keys: Mutex::default(),
            new_keys: Mutex::default(),
            news: Condvar::new(),
        }
    }

    /// Reads the file for the first time.
    pub fn read(&self) -> (Settings, Vec<String>) {
        let (settings, problems) = Settings::load(&self.paths);
        self.book().settings = settings.clone();
        (settings, problems)
    }

    /// Reads `keys.toml`.
    pub fn read_keys(&self) -> (Keys, Vec<String>) {
        let mut file = lock(&self.keys);
        file.changed = Keys::changed(&self.paths);
        let (keys, problems) = Keys::load(&self.paths);
        file.written = keys.clone();
        (keys, problems)
    }

    /// Writes other keys of the user on a worker.
    pub fn change_keys(self: &Arc<Self>, keys: Keys, mailbox: &Arc<Mailbox>) {
        *lock(&self.new_keys) = Some(keys);
        let (this, mailbox) = (Arc::clone(self), Arc::clone(mailbox));
        let write = move || {
            if let Err(error) = this.write_keys() {
                let text = fm_ui::t!("settings-not-saved", reason = error.to_string());
                mailbox.send(Message::Settings(vec![text]));
            }
        };
        if let Err(error) = spawn("save keys", write) {
            tracing::warn!(%error, "cannot save the keys");
        }
    }

    fn write_keys(&self) -> std::io::Result<()> {
        // First, so that the newest keys are the last to be written.
        let mut file = lock(&self.keys);
        let Some(keys) = lock(&self.new_keys).take() else {
            return Ok(());
        };
        let saved = keys.save(&file.written, &self.paths);
        if let Err(error) = &saved {
            tracing::warn!(%error, "cannot save the keys");
            return saved;
        }
        file.written = keys;
        file.changed = Keys::changed(&self.paths);
        Ok(())
    }

    /// The keys and what is wrong with them, when somebody else has written the file.
    fn keys_again(&self) -> Option<(Keys, Vec<String>)> {
        let now = Keys::changed(&self.paths);
        // An editor may have taken the file away for a moment.
        if now.is_none() || now == lock(&self.keys).changed || lock(&self.new_keys).is_some() {
            return None;
        }
        Some(self.read_keys())
    }

    pub fn paths(&self) -> &Paths {
        &self.paths
    }

    /// The newest ones.
    pub fn settings(&self) -> Settings {
        self.book().settings.clone()
    }

    fn book(&self) -> MutexGuard<'_, Book> {
        self.book.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Sends [`Message::Settings`] when the file is another one than last time.
    pub fn look(self: &Arc<Self>, mailbox: &Arc<Mailbox>) {
        let (this, mailbox) = (Arc::clone(self), Arc::clone(mailbox));
        let look = move || {
            if let Some(problems) = this.read_again() {
                mailbox.send(Message::Settings(problems));
            }
            if let Some((keys, problems)) = this.keys_again() {
                mailbox.send(Message::Keys(keys, problems));
            }
        };
        if let Err(error) = spawn("settings", look) {
            tracing::warn!(%error, "cannot look at the settings");
        }
    }

    /// What is wrong in the file, or `None` when it is the one of the last time.
    fn read_again(&self) -> Option<Vec<String>> {
        let now = changed(&self.paths);
        // An editor may have taken the file away for a moment.
        if now.is_none() || now == self.book().changed {
            return None;
        }
        let (mut settings, problems) = Settings::load(&self.paths);
        let mut book = self.book();
        for setting in waiting(&book) {
            let value = book.settings.get(setting);
            settings.set(setting, &value);
        }
        book.settings = settings;
        book.changed = now;
        for problem in &problems {
            tracing::warn!(problem, "settings");
        }
        Some(problems)
    }

    /// Takes over new values and writes them soon.
    pub fn change(
        self: &Arc<Self>,
        changes: &[(&'static Setting, SettingValue)],
        mailbox: &Arc<Mailbox>,
    ) {
        let mut book = self.book();
        for (setting, value) in changes {
            if !book.settings.set(setting, value) {
                tracing::warn!(setting.key, %value, "the value does not fit");
            } else if !book.waiting.contains(&setting.key) {
                book.waiting.push(setting.key);
            }
        }
        if book.waiting.is_empty() || std::mem::replace(&mut book.is_saving, true) {
            return;
        }
        drop(book);
        let (this, mailbox) = (Arc::clone(self), Arc::clone(mailbox));
        let started = spawn("save settings", move || {
            for problems in this.save() {
                mailbox.send(Message::Settings(problems));
            }
        });
        if let Err(error) = started {
            self.book().is_saving = false;
            tracing::warn!(%error, "cannot save the settings");
        }
    }

    /// Writes until nothing waits. Returns what the user has to know.
    fn save(&self) -> Vec<Vec<String>> {
        let mut told = Vec::new();
        let mut book = self.book();
        while !book.waiting.is_empty() {
            let waits = |book: &mut Book| !book.is_ending;
            let slept = self.news.wait_timeout_while(book, WRITE_AFTER, waits);
            book = slept.unwrap_or_else(PoisonError::into_inner).0;
            let (settings, known) = (book.settings.clone(), book.changed);
            let keys = book.waiting.clone();
            drop(book);
            // Somebody else has written since. Their other lines stay and count.
            let is_other = known != changed(&self.paths);
            let saved = settings.save_keys(&self.paths, &keys);
            book = self.book();
            let written: Vec<_> = waiting(&book)
                .into_iter()
                .filter(|setting| book.settings.get(setting) == settings.get(setting))
                .map(|setting| setting.key)
                .collect();
            // After a failure they stay in use and are not tried again and again.
            book.waiting.retain(|key| !written.contains(key));
            match saved {
                Err(error) => {
                    tracing::warn!(%error, "cannot save the settings");
                    told.push(vec![fm_ui::t!(
                        "settings-not-saved",
                        reason = error.to_string()
                    )]);
                }
                Ok(()) if is_other => {
                    drop(book);
                    told.extend(self.read_again());
                    book = self.book();
                }
                Ok(()) => book.changed = changed(&self.paths),
            }
        }
        book.is_saving = false;
        self.news.notify_all();
        told
    }

    /// Writes at once what still waits, at the end of the program.
    pub fn finish(&self, patience: Duration) {
        // Waits for a write that has begun. A failure is in the log.
        let _ = self.write_keys();
        let mut book = self.book();
        book.is_ending = true;
        self.news.notify_all();
        let saves = |book: &mut Book| book.is_saving;
        drop(self.news.wait_timeout_while(book, patience, saves));
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn waiting(book: &Book) -> Vec<&'static Setting> {
    let keys = book.waiting.iter();
    keys.filter_map(|key| fm_config::schema::find(key))
        .collect()
}

fn changed(paths: &Paths) -> Option<SystemTime> {
    let file: PathBuf = paths.config.join("settings.toml");
    fs::metadata(file).and_then(|file| file.modified()).ok()
}

#[cfg(test)]
mod tests {
    use fm_config::schema::find;

    use super::*;

    fn at(folder: &std::path::Path) -> Paths {
        Paths {
            config: folder.to_owned(),
            ..Paths::default()
        }
    }

    #[test]
    fn keys_go_to_their_file_and_come_from_it() {
        let folder = tempfile::tempdir().unwrap();
        let paths = at(folder.path());
        let reload = Reload::new(&paths);
        let (mut keys, _) = reload.read_keys();
        let line = |key: &str| fm_config::KeyBinding {
            context: "viewer".into(),
            key: key.into(),
            commands: vec!["view.info".into()],
            line: 0,
        };
        keys.bindings.push(line("F9"));
        *lock(&reload.new_keys) = Some(keys);
        reload.finish(Duration::from_secs(20));
        assert_eq!(Keys::load(&paths).0.bindings.len(), 1);
        assert!(reload.keys_again().is_none(), "the own write is no news");
        lock(&reload.keys).changed = None;
        assert!(reload.keys_again().is_some());
    }

    #[test]
    fn a_change_is_in_use_at_once_and_in_the_file_at_the_end() {
        let folder = tempfile::tempdir().unwrap();
        let paths = at(folder.path());
        let reload = Arc::new(Reload::new(&paths));
        reload.read();
        let mailbox = Arc::<Mailbox>::default();
        let names = find("browser.names").unwrap();
        reload.change(&[(names, SettingValue::On(false))], &mailbox);
        assert!(!reload.settings().is_on("browser.names"));
        reload.finish(Duration::from_secs(20));
        assert!(!Settings::load(&paths).0.is_on("browser.names"));
        assert!(mailbox.take().is_empty());
        // The own write is no news.
        assert_eq!(reload.read_again(), None);
    }

    #[test]
    fn lines_of_another_program_stay_and_count() {
        let folder = tempfile::tempdir().unwrap();
        let paths = at(folder.path());
        let reload = Arc::new(Reload::new(&paths));
        reload.read();
        let text = "[viewer]\nwrap_at_end = true\nfit = 3\n";
        fs::write(folder.path().join("settings.toml"), text).unwrap();
        let mailbox = Arc::<Mailbox>::default();
        let names = find("browser.names").unwrap();
        reload.change(&[(names, SettingValue::On(false))], &mailbox);
        reload.finish(Duration::from_secs(20));
        let settings = reload.settings();
        assert!(settings.viewer.wrap_at_end && !settings.is_on("browser.names"));
        assert_eq!(settings, Settings::load(&paths).0);
    }
}
