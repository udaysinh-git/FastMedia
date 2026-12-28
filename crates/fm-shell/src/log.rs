//! The log of the program: warnings and errors of its own crates in a file, since a program with
//! windows has no console on Windows.

use std::fmt::{self, Write as _};
use std::fs::{self, File};
use std::io::{self, Write as _};
use std::panic;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::UNIX_EPOCH;

use fm_config::{Paths, Settings};
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::subscriber::{Interest, set_global_default};
use tracing::{Event, Level, Metadata, Subscriber};

const NAME: &str = "fastmedia.log";
/// The log of before, once the present one is long.
const OLD: &str = "fastmedia.old.log";
const LONG: u64 = 1 << 20;
const WARN: u8 = 0;
const INFO: u8 = 1;
const DEBUG: u8 = 2;

static LEVEL: AtomicU8 = AtomicU8::new(INFO);

/// Writes to the folder of the logs from now on. The file is opened with the first line.
pub fn start(paths: &Paths) {
    let log = Log {
        folder: paths.logs.clone(),
        file: Mutex::new(None),
        spans: AtomicU64::new(1),
    };
    if set_global_default(log).is_err() {
        return;
    }
    let usual = panic::take_hook();
    panic::set_hook(Box::new(move |about| {
        let place = about.location().map(ToString::to_string);
        tracing::error!(place = place.unwrap_or_default(), "panic");
        usual(about);
    }));
}

/// Follows the setting for the level.
pub(crate) fn follow(settings: &Settings) {
    let level = match settings.text("advanced.log_level").as_str() {
        "warn" => WARN,
        "debug" => DEBUG,
        _ => INFO,
    };
    LEVEL.store(level, Ordering::Relaxed);
}

/// Other crates can write addresses and more into their events.
fn is_own(target: &str) -> bool {
    target.starts_with("fm_") || target.starts_with("fastmedia")
}

fn rank(level: Level) -> Option<u8> {
    match level {
        Level::ERROR | Level::WARN => Some(WARN),
        Level::INFO => Some(INFO),
        Level::DEBUG => Some(DEBUG),
        _ => None,
    }
}

struct Log {
    folder: PathBuf,
    /// The length comes along.
    file: Mutex<Option<(File, u64)>>,
    spans: AtomicU64,
}

impl Log {
    fn write(&self, line: &str) -> io::Result<()> {
        let mut open = self.file.lock().unwrap_or_else(PoisonError::into_inner);
        if open.as_ref().is_none_or(|(_, length)| *length > LONG) {
            // Windows renames no open file.
            *open = None;
            *open = Some(open_in(&self.folder)?);
        }
        if let Some((file, length)) = &mut *open {
            *length += line.len() as u64;
            file.write_all(line.as_bytes())?;
        }
        Ok(())
    }
}

fn open_in(folder: &Path) -> io::Result<(File, u64)> {
    fs::create_dir_all(folder)?;
    let file = folder.join(NAME);
    if fs::metadata(&file).is_ok_and(|about| about.len() > LONG) {
        // Another process can have it open. Then it grows on.
        let _ = fs::rename(&file, folder.join(OLD));
    }
    let file = File::options().create(true).append(true).open(file)?;
    // Counted from here, so that a file that cannot be renamed is not opened for each line.
    Ok((file, 0))
}

impl Subscriber for Log {
    fn register_callsite(&self, about: &'static Metadata<'static>) -> Interest {
        if is_own(about.target()) && rank(*about.level()).is_some() {
            // The level can change.
            Interest::sometimes()
        } else {
            Interest::never()
        }
    }

    fn enabled(&self, about: &Metadata<'_>) -> bool {
        let level = LEVEL.load(Ordering::Relaxed);
        about.is_event()
            && is_own(about.target())
            && rank(*about.level()).is_some_and(|rank| rank <= level)
    }

    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(self.spans.fetch_add(1, Ordering::Relaxed).max(1))
    }

    fn record(&self, _: &Id, _: &Record<'_>) {}

    fn record_follows_from(&self, _: &Id, _: &Id) {}

    fn event(&self, event: &Event<'_>) {
        let mut line = Line::default();
        event.record(&mut line);
        let now = UNIX_EPOCH.elapsed().map_or(0, |now| now.as_secs());
        let [year, month, day, hour, minute, second] =
            fm_platform::local_time(now as i64).unwrap_or_default();
        let about = event.metadata();
        let text = format!(
            "{year}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02} {:5} {}: {}{}\n",
            about.level(),
            about.target(),
            line.message,
            line.fields,
        );
        // There is nobody left to tell.
        let _ = self.write(&text);
    }

    fn enter(&self, _: &Id) {}

    fn exit(&self, _: &Id) {}
}

#[derive(Default)]
struct Line {
    message: String,
    fields: String,
}

impl Visit for Line {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        // Writing to a string does not fail.
        let _ = if field.name() == "message" {
            write!(self.message, "{value:?}")
        } else {
            write!(self.fields, " {}={value:?}", field.name())
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn problems_reach_the_file_and_a_long_one_is_put_aside() {
        let folder = tempfile::tempdir().unwrap();
        let paths = Paths::resolve(Some(folder.path().to_owned()));
        let log = || Log {
            folder: paths.logs.clone(),
            file: Mutex::new(None),
            spans: AtomicU64::new(1),
        };
        let tell = || {
            tracing::warn!(target: "fm_test", number = 7, "it broke");
            tracing::trace!(target: "fm_test", "too much");
            tracing::error!(target: "other", "a stranger");
        };
        tracing::subscriber::with_default(log(), tell);
        let file = paths.logs.join(NAME);
        let text = fs::read_to_string(&file).unwrap();
        assert!(
            text.ends_with("WARN  fm_test: it broke number=7\n"),
            "{text}"
        );
        assert_eq!(text.lines().count(), 1, "{text}");
        fs::write(&file, vec![b'x'; LONG as usize + 1]).unwrap();
        tracing::subscriber::with_default(log(), tell);
        assert!(fs::metadata(&file).unwrap().len() < 1000);
        assert!(fs::metadata(paths.logs.join(OLD)).unwrap().len() > LONG);
    }
}
