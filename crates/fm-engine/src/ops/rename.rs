//! New names for one file, and new folders. Also what all operations on local files need.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use std::{fs, thread};

use fm_core::{Location, PlaceId, VPath, VfsError, VfsErrorKind};

use super::journal::Step;
use super::{FileReport, LOOK, OpCx};

/// The longest name on the usual disks, in bytes or in the units of Windows.
const LONGEST: usize = 255;
/// How long a file may be in use, for instance by the player that has just been closed.
const PATIENCE: Duration = Duration::from_secs(2);
/// Names that are tried for a new folder.
const TRIES: u32 = 10_000;

/// Whether a system takes this as the name of a file. Does not look at the disk, so the interface
/// can ask with every key.
pub fn is_valid_name(name: &str) -> bool {
    let len = if cfg!(windows) {
        name.encode_utf16().count()
    } else {
        name.len()
    };
    (1..=LONGEST).contains(&len)
        && !matches!(name, "." | "..")
        && !name.contains(['/', '\0'])
        && (!cfg!(windows) || is_windows_name(name))
}

fn is_windows_name(name: &str) -> bool {
    let is_wrong = |c: char| c < ' ' || "<>:\"\\|?*".contains(c);
    let stem = name.split('.').next().unwrap_or_default().trim_end();
    let stem = stem.to_ascii_uppercase();
    let is_port = ["COM", "LPT"].iter().any(|port| {
        let number = stem.strip_prefix(port);
        number.is_some_and(|number| matches!(number.as_bytes(), [b'1'..=b'9']))
    });
    let is_device = matches!(&*stem, "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$");
    !name.contains(is_wrong) && !name.ends_with(['.', ' ']) && !is_port && !is_device
}

pub(super) fn rename(
    item: &Location,
    name: &str,
    cx: &OpCx<'_>,
    report: &mut FileReport,
) -> Result<(), VfsError> {
    let from = local(item)?;
    if !is_valid_name(name) || from.file_name().is_none() {
        return Err(VfsErrorKind::NameNotAllowed.into());
    }
    if from.file_name() == Some(OsStr::new(name)) {
        return Ok(());
    }
    let to = from.with_file_name(name);
    patient(cx, || move_to(from, &to))?;
    report.moved.push((item.clone(), at(&to)));
    report.touched(from);
    let from = from.to_owned();
    cx.keep(vec![Step::Moved { from, to }], report);
    Ok(())
}

pub(super) fn new_folder(
    parent: &Location,
    name: &str,
    items: &[Location],
    cx: &OpCx<'_>,
    report: &mut FileReport,
) -> Result<(), VfsError> {
    let parent = local(parent)?;
    if !is_valid_name(name) {
        return Err(VfsErrorKind::NameNotAllowed.into());
    }
    let folder = make_folder(parent, name)?;
    report.created.push(at(&folder));
    report.touched(&folder);
    let mut steps = vec![Step::Made(folder.clone())];
    for item in outermost(items) {
        if cx.cancel.is_cancelled() {
            report.cancelled = true;
            break;
        }
        let moved = local(item).and_then(|from| {
            let name = from.file_name().ok_or(VfsErrorKind::NameNotAllowed)?;
            let to = folder.join(name);
            patient(cx, || move_to(from, &to))?;
            report.touched(from);
            Ok((from.to_owned(), to))
        });
        match moved {
            Ok((from, to)) => {
                report.moved.push((item.clone(), at(&to)));
                steps.push(Step::Moved { from, to });
            }
            Err(error) => report.failed.push((item.clone(), error.into())),
        }
    }
    cx.keep(steps, report);
    Ok(())
}

/// `New folder`, `New folder (2)` and so on.
fn make_folder(parent: &Path, name: &str) -> Result<PathBuf, VfsError> {
    let mut number = 1;
    loop {
        let folder = match number {
            1 => parent.join(name),
            _ => parent.join(format!("{name} ({number})")),
        };
        match fs::create_dir(&folder) {
            Ok(()) => return Ok(folder),
            Err(error) if error.kind() == ErrorKind::AlreadyExists && number < TRIES => number += 1,
            Err(error) => return Err(failed(&folder, error)),
        }
    }
}

/// The path of a file on this computer. Files on servers and in archives cannot be changed.
pub(super) fn local(item: &Location) -> Result<&Path, VfsError> {
    let is_plain = item.place == PlaceId::LOCAL && item.member.is_none();
    let path = item.path.as_local().filter(|_| is_plain);
    path.ok_or_else(|| VfsErrorKind::Unsupported.into())
}

pub(super) fn at(path: &Path) -> Location {
    Location {
        place: PlaceId::LOCAL,
        path: VPath::local(path),
        member: None,
    }
}

/// Without the files that go along with a folder of the list.
pub(super) fn outermost(items: &[Location]) -> Vec<&Location> {
    let all: HashSet<&Path> = items
        .iter()
        .filter_map(|item| item.path.as_local())
        .collect();
    let goes_along = |item: &Location| {
        let path = item.path.as_local();
        path.is_some_and(|path| path.ancestors().skip(1).any(|above| all.contains(above)))
    };
    items.iter().filter(|item| !goes_along(item)).collect()
}

/// Tries again for a moment while another program or our own player still has the file.
pub(super) fn patient<T>(
    cx: &OpCx<'_>,
    mut work: impl FnMut() -> Result<T, VfsError>,
) -> Result<T, VfsError> {
    let begun = Instant::now();
    loop {
        match work() {
            Err(error)
                if error.kind == VfsErrorKind::Busy
                    && begun.elapsed() < PATIENCE
                    && !cx.cancel.is_cancelled() =>
            {
                thread::sleep(LOOK);
            }
            result => return result,
        }
    }
}

pub(super) fn failed(path: &Path, error: io::Error) -> VfsError {
    // ERROR_SHARING_VIOLATION and ERROR_LOCK_VIOLATION, which have no kind.
    let is_busy = cfg!(windows) && matches!(error.raw_os_error(), Some(32 | 33));
    let mut error = VfsError {
        path: Some(VPath::local(path)),
        ..error.into()
    };
    if is_busy {
        error.kind = VfsErrorKind::Busy;
    }
    error
}

/// Gives a file or a folder another place on the same drive. What is there already is never
/// replaced: then the error is `AlreadyExists`. For another drive it is `CrossesVolumes`.
pub(super) fn move_to(from: &Path, to: &Path) -> Result<(), VfsError> {
    let moved = rename_new(from, to).or_else(|error| {
        if error.kind() == ErrorKind::AlreadyExists && is_other_case(from, to) {
            fs::rename(from, to)
        } else {
            Err(error)
        }
    });
    moved.map_err(|error| failed(to, error))
}

/// `a.jpg` and `A.jpg` can be the same file, which then is in its own way.
#[cfg(unix)]
fn is_other_case(from: &Path, to: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;

    let folded = |path: &Path| {
        path.file_name()
            .map(|name| name.to_string_lossy().to_lowercase())
    };
    let id = |path: &Path| fs::symlink_metadata(path).map(|about| (about.dev(), about.ino()));
    from.parent() == to.parent()
        && folded(from) == folded(to)
        && matches!((id(from), id(to)), (Ok(from), Ok(to)) if from == to)
}

/// Windows does that by itself.
#[cfg(windows)]
fn is_other_case(_: &Path, _: &Path) -> bool {
    false
}

#[cfg(unix)]
fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    use rustix::io::Errno;

    match renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE) {
        // Some file systems cannot look and rename in one step.
        Err(Errno::INVAL | Errno::NOSYS | Errno::NOTSUP) => {
            if fs::symlink_metadata(to).is_ok() {
                return Err(ErrorKind::AlreadyExists.into());
            }
            fs::rename(from, to)
        }
        result => result.map_err(Into::into),
    }
}

/// `fs::rename` replaces files, so Windows is asked directly.
#[cfg(windows)]
#[allow(unsafe_code)]
fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;

    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;

    // The full form of a path may be longer than 260 characters.
    let wide = |path: &Path| {
        let folder = path.parent().and_then(|folder| folder.canonicalize().ok());
        let full = folder
            .zip(path.file_name())
            .map(|(folder, name)| folder.join(name));
        let path = full.as_deref().unwrap_or(path);
        let units = path.as_os_str().encode_wide();
        units.chain([0]).collect::<Vec<u16>>()
    };
    let (from, to) = (wide(from), wide(to));
    // SAFETY: both texts end with a zero and stay where they are until the call returns.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
