//! Deleting: to the trash of the system, or for good.
//!
//! On Windows and Linux the crate `trash` puts files there. On macOS the system is asked directly,
//! because only then it says where the file has gone.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use fm_core::{Location, VfsError, VfsErrorKind};

use super::journal::Step;
use super::rename::{failed, local, outermost, patient};
use super::{FileProgress, FileReport, LOOK, OpCx};

pub(super) use system::{Trashed, trash as put};

/// A file fails with `Unsupported` when its drive has no trash. The interface then asks whether to
/// delete it for good.
pub(super) fn trash(
    items: &[Location],
    cx: &OpCx<'_>,
    report: &mut FileReport,
) -> Result<(), VfsError> {
    let mut steps = Vec::new();
    each(items, cx, report, |path| {
        steps.push(Step::Trashed(system::trash(path)?));
        Ok(())
    });
    cx.keep(steps, report);
    Ok(())
}

pub(super) fn delete(
    items: &[Location],
    cx: &OpCx<'_>,
    report: &mut FileReport,
) -> Result<(), VfsError> {
    each(items, cx, report, remove);
    Ok(())
}

/// Takes the files away one by one. One that stays does not keep the others.
fn each(
    items: &[Location],
    cx: &OpCx<'_>,
    report: &mut FileReport,
    mut take: impl FnMut(&Path) -> Result<(), VfsError>,
) {
    let items = outermost(items);
    let mut told = Instant::now();
    for (index, item) in items.iter().enumerate() {
        if cx.cancel.is_cancelled() {
            report.cancelled = true;
            return;
        }
        if told.elapsed() > LOOK * 2 {
            told = Instant::now();
            cx.progress(FileProgress {
                done: index as u32,
                total: items.len() as u32,
                ..FileProgress::default()
            });
        }
        let result = local(item).and_then(|path| {
            // A folder that fails can have lost a part.
            report.touched(path);
            patient(cx, || take(path))
        });
        match result {
            Ok(()) => report.gone.push((*item).clone()),
            Err(error) => report.failed.push(((*item).clone(), error.into())),
        }
    }
}

/// Never follows a link.
fn remove(path: &Path) -> Result<(), VfsError> {
    let error = |error| failed(path, error);
    let kind = fs::symlink_metadata(path).map_err(error)?.file_type();
    let removed = if kind.is_symlink() {
        fs::remove_file(path).or_else(|error| {
            // Windows has another kind of link for folders.
            if cfg!(windows) {
                fs::remove_dir(path)
            } else {
                Err(error)
            }
        })
    } else if kind.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    };
    removed.map_err(error)
}

/// Puts files back to where they were. Never replaces what has taken their place.
pub(super) fn restore(items: Vec<Trashed>) -> Vec<(Trashed, Result<(), VfsError>)> {
    if items.is_empty() {
        return Vec::new();
    }
    let known = system::look();
    let back = |item: &Trashed| {
        let to = item.from();
        if fs::symlink_metadata(to).is_ok() {
            return Err(at(to, VfsErrorKind::AlreadyExists));
        }
        if let Some(folder) = to.parent() {
            fs::create_dir_all(folder).map_err(|error| failed(folder, error))?;
        }
        system::restore(item, &known)
    };
    let restored = items.into_iter().map(|item| {
        let result = back(&item);
        (item, result)
    });
    restored.collect()
}

fn at(path: &Path, kind: VfsErrorKind) -> VfsError {
    VfsError {
        path: Some(fm_core::VPath::local(path)),
        ..kind.into()
    }
}

#[cfg(target_os = "macos")]
mod system {
    use objc2_foundation::{NSFeatureUnsupportedError, NSFileManager, NSString, NSURL};

    use super::*;
    use crate::ops::rename::move_to;

    pub struct Trashed {
        from: PathBuf,
        /// In the trash, where the name can be another one.
        to: PathBuf,
    }

    impl Trashed {
        pub fn from(&self) -> &Path {
            &self.from
        }
    }

    pub fn trash(path: &Path) -> Result<Trashed, VfsError> {
        let about = fs::symlink_metadata(path).map_err(|error| failed(path, error))?;
        let text = path.to_str();
        let text = text.ok_or_else(|| at(path, VfsErrorKind::NameNotAllowed))?;
        // A link to a folder is no folder here, or the folder would go in its place.
        let url = NSURL::fileURLWithPath_isDirectory(&NSString::from_str(text), about.is_dir());
        let mut gone_to = None;
        NSFileManager::defaultManager()
            .trashItemAtURL_resultingItemURL_error(&url, Some(&mut gone_to))
            .map_err(|error| {
                let kind = if error.code() == NSFeatureUnsupportedError {
                    VfsErrorKind::Unsupported
                } else if fs::symlink_metadata(path).is_err() {
                    VfsErrorKind::NotFound
                } else {
                    VfsErrorKind::Other
                };
                VfsError {
                    source: Some(error.localizedDescription().to_string().into()),
                    ..at(path, kind)
                }
            })?;
        let to = gone_to.and_then(|url| url.path());
        Ok(Trashed {
            from: path.to_owned(),
            to: to.map(|to| to.to_string().into()).unwrap_or_default(),
        })
    }

    /// Every file is known by its place, so nobody has to look.
    pub struct Known;

    pub fn look() -> Known {
        Known
    }

    pub fn restore(item: &Trashed, _: &Known) -> Result<(), VfsError> {
        move_to(&item.to, &item.from)
    }
}

#[cfg(not(target_os = "macos"))]
mod system {
    use std::ops::RangeInclusive;
    use std::time::{SystemTime, UNIX_EPOCH};

    use ::trash::{Error, TrashItem, os_limited};

    use super::*;

    /// Seconds, since the date in the trash is rounded.
    const APART: i64 = 2;

    pub struct Trashed {
        from: PathBuf,
        /// The same place as the trash writes it: without links and short names.
        real: PathBuf,
        /// Seconds since 1970, from before to after.
        when: RangeInclusive<i64>,
        #[cfg_attr(
            windows,
            expect(dead_code, reason = "a recycle bin is on the same drive")
        )]
        modified: Option<SystemTime>,
    }

    impl Trashed {
        pub fn from(&self) -> &Path {
            &self.from
        }
    }

    pub fn trash(path: &Path) -> Result<Trashed, VfsError> {
        let about = fs::symlink_metadata(path).map_err(|error| failed(path, error))?;
        let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
            return Err(at(path, VfsErrorKind::NameNotAllowed));
        };
        let real = folder.canonicalize().map_err(|error| failed(path, error))?;
        let begun = now();
        ::trash::delete(path).map_err(|error| explain(path, error))?;
        if fs::symlink_metadata(path).is_ok() {
            return Err(at(path, VfsErrorKind::Other));
        }
        Ok(Trashed {
            from: path.to_owned(),
            real: real.join(name),
            when: begun - APART..=now() + APART,
            modified: about.modified().ok(),
        })
    }

    fn now() -> i64 {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        now.map_or(0, |now| now.as_secs() as i64)
    }

    /// All that is in the trash. Read once for all files, because it can be full.
    pub fn look() -> Result<Vec<TrashItem>, String> {
        os_limited::list().map_err(|error| error.to_string())
    }

    pub fn restore(item: &Trashed, known: &Result<Vec<TrashItem>, String>) -> Result<(), VfsError> {
        let known = known.as_ref().map_err(|error| VfsError {
            source: Some(error.clone().into()),
            ..at(&item.from, VfsErrorKind::Other)
        })?;
        let wanted = plain(&item.real);
        let is_it = |known: &&TrashItem| {
            item.when.contains(&known.time_deleted) && plain(&known.original_path()) == wanted
        };
        // An older file of the same name can be there too.
        let found = known
            .iter()
            .filter(is_it)
            .max_by_key(|known| known.time_deleted)
            .ok_or_else(|| at(&item.from, VfsErrorKind::NotFound))?;
        put_back(item, found)
    }

    #[cfg(windows)]
    fn put_back(item: &Trashed, found: &TrashItem) -> Result<(), VfsError> {
        os_limited::restore_all([found.clone()]).map_err(|error| explain(&item.from, error))
    }

    /// The crate leaves an empty file behind when it cannot move the file back.
    #[cfg(unix)]
    fn put_back(item: &Trashed, found: &TrashItem) -> Result<(), VfsError> {
        let info = Path::new(&found.id);
        let trash = info.parent().and_then(Path::parent);
        let (Some(trash), Some(name)) = (trash, info.file_stem()) else {
            return Err(at(&item.from, VfsErrorKind::NotFound));
        };
        let file = trash.join("files").join(name);
        match crate::ops::rename::move_to(&file, &item.from) {
            Err(error) if error.kind == VfsErrorKind::CrossesVolumes => {
                copy_back(&file, item).map_err(|error| failed(&item.from, error))?;
            }
            result => result?,
        }
        if let Err(error) = fs::remove_file(info) {
            tracing::warn!(%error, ?info, "a note stays in the trash");
        }
        Ok(())
    }

    /// From the trash in the home folder to a drive that has none. A folder stays in the trash.
    #[cfg(unix)]
    fn copy_back(file: &Path, item: &Trashed) -> std::io::Result<()> {
        if !fs::symlink_metadata(file)?.is_file() {
            return Err(std::io::ErrorKind::CrossesDevices.into());
        }
        let new = fs::File::create_new(&item.from)?;
        let copied = fs::copy(file, &item.from).and_then(|_| {
            if let Some(modified) = item.modified {
                new.set_modified(modified)?;
            }
            new.sync_all()
        });
        if let Err(error) = copied {
            // Only the unfinished copy. The file is still in the trash.
            let _ = fs::remove_file(&item.from);
            return Err(error);
        }
        fs::remove_file(file)
    }

    /// A form in which two paths can be compared.
    fn plain(path: &Path) -> PathBuf {
        if cfg!(unix) {
            return path.to_owned();
        }
        let text = path.to_string_lossy().to_lowercase();
        match text.strip_prefix(r"\\?\unc\") {
            Some(share) => format!(r"\\{share}").into(),
            None => text.strip_prefix(r"\\?\").unwrap_or(&text).into(),
        }
    }

    fn explain(path: &Path, error: Error) -> VfsError {
        let kind = match &error {
            #[cfg(unix)]
            Error::FileSystem { source, .. } => match source.kind().into() {
                VfsErrorKind::CrossesVolumes => VfsErrorKind::Unsupported,
                kind => kind,
            },
            Error::Os { code, .. } => kind_of(*code as u32),
            Error::RestoreCollision { .. } => VfsErrorKind::AlreadyExists,
            Error::TargetedRoot => VfsErrorKind::NameNotAllowed,
            Error::CouldNotAccess { .. } => VfsErrorKind::NotFound,
            _ => VfsErrorKind::Other,
        };
        VfsError {
            source: Some(error.into()),
            ..at(path, kind)
        }
    }

    /// What Windows says, from `sherrors.h` and `winerror.h`.
    fn kind_of(code: u32) -> VfsErrorKind {
        match code {
            // The bin is off, missing, too small for the file or cannot hold its path, and folders
            // that know nothing of a bin.
            0x8027_0035..=0x8027_0038 | 0x8027_003A | 0x8000_4001 | 0x8000_4002 => {
                VfsErrorKind::Unsupported
            }
            // In use by another program.
            0x8027_0027 | 0x8027_0028 | 0x8007_0020 | 0x8007_0021 => VfsErrorKind::Busy,
            0x8007_0005 | 0x8027_0002 | 0x8027_0021 | 0x8027_0022 => VfsErrorKind::PermissionDenied,
            0x8007_0002 | 0x8007_0003 => VfsErrorKind::NotFound,
            0x8007_007B => VfsErrorKind::NameNotAllowed,
            _ => VfsErrorKind::Other,
        }
    }
}
