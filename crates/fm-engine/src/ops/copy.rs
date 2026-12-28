//! Copies and moves files, with progress and questions about names that exist.
//!
//! A file is written under another name first and gets its own when it is whole. A file that moves
//! to another drive leaves its old place after that. Nothing that exists is replaced unless the user
//! has said so, and then it goes to the trash where there is one.

use std::collections::HashSet;
use std::ffi::OsString;
use std::fs::{self, File, Metadata};
use std::io::{ErrorKind, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use fm_core::{Location, VfsError, VfsErrorKind};

use super::journal::Step;
use super::rename::{at, failed, local, move_to, outermost, patient};
use super::{Choice, Conflict, FileProgress, FileReport, OpCx, Transfer, trash};

/// Between two looks at the stop sign.
const BLOCK: usize = 1 << 20;
/// Windows copies smaller files itself, with everything that belongs to them.
const SMALL: u64 = 64 << 20;
/// Shorter work tells nobody how far it is.
const QUIET: Duration = Duration::from_millis(500);
const TELL: Duration = Duration::from_millis(200);
/// Another program can take a free name between the look and the move.
const TRIES: u32 = 10;

pub(super) fn transfer(
    items: &[Location],
    to: &Location,
    how: Transfer,
    cx: &OpCx<'_>,
    report: &mut FileReport,
) -> Result<(), VfsError> {
    let folder = local(to)?;
    let real = folder
        .canonicalize()
        .map_err(|error| failed(folder, error))?;
    if !real.is_dir() {
        return Err(VfsErrorKind::NotAFolder.into());
    }
    let mut seen = HashSet::new();
    let items: Vec<_> = outermost(items)
        .into_iter()
        .filter(|item| seen.insert(*item))
        .collect();
    let mut work = Work::new(how, cx, report);
    let mut result = work.count(&items, folder);
    for item in items {
        result = result.and_then(|()| work.top(item, folder, &real));
    }
    let steps = std::mem::take(&mut work.steps);
    cx.keep(steps, report);
    result
}

/// Moves one file to another drive and replaces nothing.
pub(super) fn carry(
    from: &Path,
    to: &Path,
    cx: &OpCx<'_>,
    report: &mut FileReport,
) -> Result<(), VfsError> {
    let about = fs::symlink_metadata(from).map_err(|error| failed(from, error))?;
    if about.is_dir() {
        return Err(VfsErrorKind::CrossesVolumes.into());
    }
    let mut work = Work::new(Transfer::Move, cx, report);
    work.by_hand = true;
    work.file(from, &about, to, false)
}

/// Whether a file has to be copied to get there.
pub(super) fn is_other_drive(from: &Path, folder: &Path) -> bool {
    // A test has only one drive, so a folder plays the other one.
    if cfg!(test) {
        let marked = |path: &Path| path.iter().any(|part| part == "other drive");
        return marked(from) != marked(folder);
    }
    let drives = (drive(from), drive(folder));
    matches!(drives, (Some(from), Some(to)) if from != to)
}

#[cfg(unix)]
fn drive(path: &Path) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;

    fs::symlink_metadata(path).ok().map(|about| about.dev())
}

#[cfg(windows)]
fn drive(path: &Path) -> Option<OsString> {
    let full = path.parent().unwrap_or(path).canonicalize().ok()?;
    Some(full.iter().next()?.to_ascii_uppercase())
}

struct Meter {
    state: FileProgress,
    begun: Instant,
    told: Option<Instant>,
}

impl Meter {
    fn tell(&mut self, cx: &OpCx<'_>) {
        let is_due = self.told.is_none_or(|told| told.elapsed() >= TELL);
        if is_due && self.begun.elapsed() >= QUIET {
            self.told = Some(Instant::now());
            cx.progress(self.state.clone());
        }
    }

    fn read(&mut self, bytes: u64, cx: &OpCx<'_>) {
        self.state.bytes_left = self.state.bytes_left.saturating_sub(bytes);
        self.tell(cx);
    }

    fn done(&mut self, cx: &OpCx<'_>) {
        self.state.done += 1;
        self.state.total = self.state.total.max(self.state.done);
        self.tell(cx);
    }
}

/// What was done with the file that was in the way.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Old {
    None,
    Trashed,
    /// Its drive has no trash. It stays until the new one takes its place in one step.
    Stays,
}

struct Work<'a, 'b> {
    cx: &'a OpCx<'b>,
    report: &'a mut FileReport,
    how: Transfer,
    steps: Vec<Step>,
    meter: Meter,
    /// The answer that the user has given for all that follow.
    for_all: Option<Choice>,
    /// The way leads to another drive, so nothing can be renamed.
    by_hand: bool,
    /// Inside a folder that this operation has copied. It is taken back as a whole.
    inside_new: bool,
}

fn is_over(error: &VfsError) -> bool {
    matches!(error.kind, VfsErrorKind::Cancelled | VfsErrorKind::NoSpace)
}

fn about(path: &Path) -> Result<Metadata, VfsError> {
    fs::symlink_metadata(path).map_err(|error| failed(path, error))
}

impl<'a, 'b> Work<'a, 'b> {
    fn new(how: Transfer, cx: &'a OpCx<'b>, report: &'a mut FileReport) -> Self {
        Self {
            cx,
            report,
            how,
            steps: Vec::new(),
            meter: Meter {
                state: FileProgress::default(),
                begun: Instant::now(),
                told: None,
            },
            for_all: None,
            by_hand: false,
            inside_new: false,
        }
    }

    fn check(&self) -> Result<(), VfsError> {
        if self.cx.cancel.is_cancelled() {
            Err(VfsErrorKind::Cancelled.into())
        } else {
            Ok(())
        }
    }

    /// How much there is to do. What cannot be read shows up later.
    fn count(&mut self, items: &[&Location], folder: &Path) -> Result<(), VfsError> {
        let mut waiting = Vec::new();
        for path in items.iter().filter_map(|item| local(item).ok()) {
            if self.how == Transfer::Move && !is_other_drive(path, folder) {
                self.meter.state.total += 1;
            } else {
                waiting.push(path.to_owned());
            }
        }
        while let Some(path) = waiting.pop() {
            self.check()?;
            let Ok(about) = about(&path) else { continue };
            if about.is_dir() {
                let entries = fs::read_dir(&path).into_iter().flatten().flatten();
                waiting.extend(entries.map(|entry| entry.path()));
            } else {
                self.meter.state.total += 1;
                self.meter.state.bytes_left += about.len();
            }
        }
        Ok(())
    }

    /// One of the items that the user has chosen. An error here ends the whole operation.
    fn top(&mut self, item: &Location, folder: &Path, real: &Path) -> Result<(), VfsError> {
        match self.item(item, folder, real) {
            Ok(Some(new)) => {
                match self.how {
                    Transfer::Copy => self.report.created.push(at(&new)),
                    Transfer::Move => self.report.moved.push((item.clone(), at(&new))),
                }
                Ok(())
            }
            Ok(None) => Ok(()),
            Err(error) if is_over(&error) => Err(error),
            Err(error) => {
                self.report.failed.push((item.clone(), error.into()));
                Ok(())
            }
        }
    }

    fn item(
        &mut self,
        item: &Location,
        folder: &Path,
        real: &Path,
    ) -> Result<Option<PathBuf>, VfsError> {
        let from = local(item)?;
        let (Some(name), Some(parent)) = (from.file_name(), from.parent()) else {
            return Err(VfsErrorKind::NameNotAllowed.into());
        };
        let is_folder = about(from)?.is_dir();
        let own = |path: &Path| path.canonicalize().map_err(|error| failed(path, error));
        if is_folder && real.starts_with(own(from)?) {
            return Err(VfsErrorKind::NameNotAllowed.into());
        }
        let mut wanted = folder.join(name);
        if own(parent)? == real {
            match self.how {
                Transfer::Move => return Ok(None),
                // A copy beside its original gets another name without a question.
                Transfer::Copy => wanted = free(&wanted, is_folder),
            }
        }
        self.by_hand = is_other_drive(from, folder);
        self.place(from, &wanted)
    }

    /// Puts a file or a folder to `wanted` and asks when something is there. Returns the new place,
    /// or `None` when it or a part of it has stayed.
    fn place(&mut self, from: &Path, wanted: &Path) -> Result<Option<PathBuf>, VfsError> {
        let about = about(from)?;
        let mut to = wanted.to_owned();
        let mut tries = 0;
        loop {
            self.check()?;
            let mut replace = false;
            if let Ok(old) = fs::symlink_metadata(&to) {
                if about.is_dir() && old.is_dir() {
                    let is_whole = self.join(from, &to)?;
                    return Ok(is_whole.then_some(to));
                }
                match self.choose(from, &to)? {
                    Choice::Skip => {
                        self.skip(from, &about);
                        return Ok(None);
                    }
                    Choice::KeepBoth => to = free(wanted, about.is_dir()),
                    // It would go to the trash together with the folder around it.
                    Choice::Replace if from.starts_with(&to) => {
                        return Err(VfsErrorKind::NameNotAllowed.into());
                    }
                    Choice::Replace => replace = true,
                }
            }
            let put = if about.is_dir() {
                self.folder(from, &to, replace)
            } else {
                self.file(from, &about, &to, replace).map(|()| true)
            };
            match put {
                Ok(is_whole) => return Ok(is_whole.then_some(to)),
                // Somebody was faster.
                Err(error) if error.kind == VfsErrorKind::AlreadyExists && tries < TRIES => {
                    tries += 1;
                }
                Err(error) => return Err(error),
            }
        }
    }

    fn choose(&mut self, from: &Path, to: &Path) -> Result<Choice, VfsError> {
        if let Some(choice) = self.for_all {
            return Ok(choice);
        }
        let answer = self.cx.ask(Conflict {
            from: at(from),
            to: at(to),
            companions: Vec::new(),
        })?;
        if answer.for_all {
            self.for_all = Some(answer.choice);
        }
        Ok(answer.choice)
    }

    fn skip(&mut self, from: &Path, about: &Metadata) {
        if self.how == Transfer::Copy || self.by_hand {
            self.meter.read(about.len(), self.cx);
        }
        self.meter.done(self.cx);
        tracing::debug!(?from, "stays where it is");
    }

    /// Makes room for the new file. The user has agreed to it.
    fn clear(&mut self, to: &Path, replace: bool, for_folder: bool) -> Result<Old, VfsError> {
        if !replace {
            return Ok(Old::None);
        }
        let old = about(to)?;
        match patient(self.cx, || trash::put(to)) {
            Ok(trashed) => {
                self.steps.push(Step::Trashed(trashed));
                Ok(Old::Trashed)
            }
            Err(error)
                if error.kind == VfsErrorKind::Unsupported && !for_folder && !old.is_dir() =>
            {
                Ok(Old::Stays)
            }
            Err(error) => Err(error),
        }
    }

    /// The new file did not come, so the old one goes back.
    fn give_back(&mut self, old: Old) {
        if old != Old::Trashed {
            return;
        }
        let Some(Step::Trashed(trashed)) = self.steps.pop() else {
            return;
        };
        for (trashed, result) in trash::restore(vec![trashed]) {
            if let Err(error) = result {
                self.report.failed.push((at(trashed.from()), error.into()));
                self.steps.push(Step::Trashed(trashed));
            }
        }
    }

    /// Gives the file its place in one step.
    fn settle(&self, from: &Path, to: &Path, old: Old) -> Result<(), VfsError> {
        patient(self.cx, || {
            if old == Old::Stays {
                fs::rename(from, to).map_err(|error| failed(to, error))
            } else {
                move_to(from, to)
            }
        })
    }

    fn touched(&mut self, from: &Path, to: &Path) {
        self.report.touched(to);
        if self.how == Transfer::Move {
            self.report.touched(from);
        }
    }

    /// Renames a file or a folder. False when it is on another drive.
    fn renamed(&mut self, from: &Path, to: &Path, old: Old) -> Result<bool, VfsError> {
        match self.settle(from, to, old) {
            Ok(()) => {
                self.steps.push(Step::Moved {
                    from: from.to_owned(),
                    to: to.to_owned(),
                });
                self.touched(from, to);
                self.meter.done(self.cx);
                Ok(true)
            }
            Err(error) => {
                self.give_back(old);
                if error.kind == VfsErrorKind::CrossesVolumes {
                    self.by_hand = true;
                    Ok(false)
                } else {
                    Err(error)
                }
            }
        }
    }

    fn file(
        &mut self,
        from: &Path,
        about: &Metadata,
        to: &Path,
        replace: bool,
    ) -> Result<(), VfsError> {
        if self.how == Transfer::Move && !self.by_hand {
            let old = self.clear(to, replace, false)?;
            if self.renamed(from, to, old)? {
                return Ok(());
            }
        }
        let part = self.copy(from, about, to.parent().unwrap_or(to))?;
        let drop_part = || {
            // Only the copy. The file itself is still where it was.
            let _ = fs::remove_file(&part);
        };
        let old = self
            .clear(to, replace, false)
            .inspect_err(|_| drop_part())?;
        if let Err(error) = self.settle(&part, to, old) {
            drop_part();
            self.give_back(old);
            return Err(error);
        }
        if self.how == Transfer::Move {
            if let Err(error) = self.take_away(from, about) {
                // It is in one of the two places, never in both.
                let _ = fs::remove_file(to);
                self.give_back(old);
                return Err(error);
            }
            self.steps.push(Step::Moved {
                from: from.to_owned(),
                to: to.to_owned(),
            });
        } else if !self.inside_new {
            self.steps.push(Step::Copied(to.to_owned()));
        }
        self.touched(from, to);
        self.meter.done(self.cx);
        Ok(())
    }

    /// Removes the original of a copy. It stays when somebody has written to it since `then`.
    fn take_away(&self, from: &Path, then: &Metadata) -> Result<(), VfsError> {
        let Ok(now) = fs::symlink_metadata(from) else {
            return Ok(());
        };
        if now.len() != then.len() || now.modified().ok() != then.modified().ok() {
            return Err(VfsErrorKind::Busy.into());
        }
        let gone = patient(self.cx, || {
            fs::remove_file(from).map_err(|error| failed(from, error))
        });
        match gone {
            // The copy is the only one then.
            Err(_) if fs::symlink_metadata(from).is_err() => Ok(()),
            result => result,
        }
    }

    /// Copies a file under a name of ours into `folder`.
    fn copy(&mut self, from: &Path, about: &Metadata, folder: &Path) -> Result<PathBuf, VfsError> {
        let (part, file) = new_part(folder)?;
        match self.fill(from, about, &part, file) {
            Ok(()) => Ok(part),
            Err(error) => {
                let _ = fs::remove_file(&part);
                Err(error)
            }
        }
    }

    fn fill(
        &mut self,
        from: &Path,
        about: &Metadata,
        part: &Path,
        mut file: File,
    ) -> Result<(), VfsError> {
        let wrong = |error| failed(part, error);
        #[cfg(unix)]
        if about.is_symlink() {
            drop(file);
            fs::remove_file(part).map_err(wrong)?;
            let target = fs::read_link(from).map_err(|error| failed(from, error))?;
            return std::os::unix::fs::symlink(target, part).map_err(wrong);
        }
        // A pipe or a device would never end.
        let of_target = fs::metadata(from).map_err(|error| failed(from, error))?;
        if !of_target.is_file() {
            return Err(VfsErrorKind::Unsupported.into());
        }
        let clones = cfg!(target_os = "macos") && !self.by_hand;
        if clones || cfg!(windows) && about.len() <= SMALL {
            drop(file);
            if clones {
                // The system shares the contents, but only with a file that is new.
                fs::remove_file(part).map_err(wrong)?;
            }
            fs::copy(from, part).map_err(|error| failed(from, error))?;
            self.meter.read(about.len(), self.cx);
            if self.how == Transfer::Move
                && let Ok(file) = File::options().write(true).open(part)
            {
                file.sync_all().map_err(wrong)?;
            }
            return Ok(());
        }
        let mut source = File::open(from).map_err(|error| failed(from, error))?;
        let mut block = vec![0; BLOCK];
        loop {
            self.check()?;
            let read = match source.read(&mut block) {
                Ok(0) => break,
                Ok(read) => read,
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                Err(error) => return Err(failed(from, error)),
            };
            file.write_all(&block[..read]).map_err(wrong)?;
            self.meter.read(read as u64, self.cx);
        }
        crate::beside::copy(from, part);
        // Some drives know neither, and the contents count more.
        let _ = fs::set_permissions(part, of_target.permissions());
        if let Ok(modified) = of_target.modified() {
            let _ = file.set_modified(modified);
        }
        if self.how == Transfer::Move {
            // The original goes after this.
            file.sync_all().map_err(wrong)?;
        }
        Ok(())
    }

    /// A folder to a place where none is. False when a part of it has stayed.
    fn folder(&mut self, from: &Path, to: &Path, replace: bool) -> Result<bool, VfsError> {
        if self.how == Transfer::Move && !self.by_hand {
            let old = self.clear(to, replace, true)?;
            if self.renamed(from, to, old)? {
                return Ok(true);
            }
        }
        let old = self.clear(to, replace, true)?;
        if let Err(error) = fs::create_dir(to) {
            self.give_back(old);
            return Err(failed(to, error));
        }
        self.report.touched(to);
        let was_inside = self.inside_new;
        if self.how == Transfer::Move {
            self.steps.push(Step::Made(to.to_owned()));
        } else if !was_inside {
            self.steps.push(Step::Copied(to.to_owned()));
            self.inside_new = true;
        }
        let is_whole = self.contents(from, to);
        self.inside_new = was_inside;
        #[cfg(unix)]
        if let Ok(about) = fs::metadata(from) {
            // After the files, since nothing can be written into a folder that is read only.
            let _ = fs::set_permissions(to, about.permissions());
        }
        self.leave(from, is_whole?)
    }

    /// Puts the contents of a folder into another one that exists.
    fn join(&mut self, from: &Path, to: &Path) -> Result<bool, VfsError> {
        let full = |path: &Path| path.canonicalize().ok();
        if full(from).is_some() && full(from) == full(to) {
            return Ok(false);
        }
        let is_whole = self.contents(from, to)?;
        self.leave(from, is_whole)
    }

    fn contents(&mut self, from: &Path, to: &Path) -> Result<bool, VfsError> {
        let wrong = |error| failed(from, error);
        let entries: Result<Vec<_>, _> = fs::read_dir(from).map_err(wrong)?.collect();
        let mut is_whole = true;
        for entry in entries.map_err(wrong)? {
            let path = entry.path();
            match self.place(&path, &to.join(entry.file_name())) {
                Ok(new) => is_whole &= new.is_some(),
                Err(error) if is_over(&error) => return Err(error),
                Err(error) => {
                    is_whole = false;
                    self.report.failed.push((at(&path), error.into()));
                }
            }
        }
        Ok(is_whole)
    }

    /// Takes the folder away that has moved. Only an empty one goes.
    fn leave(&mut self, from: &Path, is_whole: bool) -> Result<bool, VfsError> {
        if self.how == Transfer::Copy || !is_whole {
            return Ok(is_whole);
        }
        self.report.touched(from);
        fs::remove_dir(from).map_err(|error| failed(from, error))?;
        self.steps.push(Step::Removed(from.to_owned()));
        Ok(true)
    }
}

/// An empty file that nobody else has.
fn new_part(folder: &Path) -> Result<(PathBuf, File), VfsError> {
    static NUMBER: AtomicU32 = AtomicU32::new(0);
    loop {
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let part = folder.join(format!(".fastmedia-{}-{number}.part", process::id()));
        match File::create_new(&part) {
            Ok(file) => return Ok((part, file)),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(failed(&part, error)),
        }
    }
}

/// `a.jpg`, `a (2).jpg` and so on, the first that is not there.
pub(super) fn free(wanted: &Path, is_folder: bool) -> PathBuf {
    let whole = wanted.file_name().unwrap_or_default();
    let (stem, extension) = if is_folder {
        (whole, None)
    } else {
        (wanted.file_stem().unwrap_or(whole), wanted.extension())
    };
    let mut number = 2;
    let mut path = wanted.to_owned();
    while fs::symlink_metadata(&path).is_ok() {
        let mut name = OsString::from(stem);
        name.push(format!(" ({number})"));
        if let Some(extension) = extension {
            name.push(".");
            name.push(extension);
        }
        path = wanted.with_file_name(name);
        number += 1;
    }
    path
}

#[cfg(windows)]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drive_is_known_by_its_letter() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("a");
        fs::write(&file, "a").unwrap();
        assert_eq!(drive(&file), drive(&folder.path().join("b")));
    }
}
