use std::ffi::OsStr;
use std::fs::{self, DirEntry, FileType, Metadata};
use std::io::{self, Read};
use std::path::Path;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use fm_core::{
    ByteSource, Cancel, EntryFlags, MediaKind, PlaceId, SNIFF_LEN, VPath, Version, VfsError,
    VfsErrorKind, Volume, is_shared_name,
};

use crate::archive::{self, Archive, Shelf};
use crate::open::open_path;
use crate::storage::{Caps, Entry, ListOpts, ListPage, Stat, Storage};

/// Entries per page, unless reading them takes longer than `PAGE_TIME`.
const PAGE: usize = 128;
const PAGE_TIME: Duration = Duration::from_millis(5);

/// The disks of this computer, and whatever the system shows as a folder.
#[derive(Clone, Copy, Debug, Default)]
pub struct LocalStorage;

impl Storage for LocalStorage {
    fn place(&self) -> PlaceId {
        PlaceId::LOCAL
    }

    fn caps(&self) -> Caps {
        Caps {
            stats_in_list: cfg!(windows),
            ignores_case: cfg!(any(windows, target_os = "macos")),
            range_read: true,
            server_thumbs: false,
            stable_mtime: true,
        }
    }

    fn list(
        &self,
        folder: &VPath,
        opts: ListOpts,
        cancel: &Cancel,
        page: &mut dyn FnMut(ListPage) -> Result<(), VfsError>,
    ) -> Result<(), VfsError> {
        if let Some((archive, inner)) = archive(folder, true, cancel)? {
            let entries = archive.list(&inner)?;
            return page(ListPage { entries });
        }
        let path = local(folder)?;
        // The parent of a file name without a folder is empty.
        let read = if path.as_os_str().is_empty() {
            Path::new(".")
        } else {
            path
        };
        let failed = |error| failed(path, error);
        let mut entries = Vec::with_capacity(PAGE);
        let mut begun = Instant::now();
        for item in fs::read_dir(read).map_err(failed)? {
            if cancel.is_cancelled() {
                return Err(VfsErrorKind::Cancelled.into());
            }
            entries.extend(entry(&item.map_err(failed)?, opts.stats));
            if entries.len() >= PAGE || begun.elapsed() >= PAGE_TIME {
                let entries = std::mem::replace(&mut entries, Vec::with_capacity(PAGE));
                page(ListPage { entries })?;
                begun = Instant::now();
            }
        }
        page(ListPage { entries })
    }

    fn stat(&self, path: &VPath, cancel: &Cancel) -> Result<Stat, VfsError> {
        if cancel.is_cancelled() {
            return Err(VfsErrorKind::Cancelled.into());
        }
        if let Some((archive, inner)) = archive(path, false, cancel)? {
            return archive.stat(&inner);
        }
        let path = local(path)?;
        let own = fs::symlink_metadata(path).map_err(|error| failed(path, error))?;
        let name = path.file_name().unwrap_or_default();
        Ok(describe(name, own.file_type(), Some(own), || path.into()))
    }

    fn open(
        &self,
        path: &VPath,
        max_bytes: u64,
        cancel: &Cancel,
    ) -> Result<Arc<dyn ByteSource>, VfsError> {
        if let Some((archive, inner)) = archive(path, false, cancel)? {
            return archive.open_whole(&inner, max_bytes, cancel);
        }
        open_path(local(path)?, max_bytes, cancel)
    }
}

/// Whether a path goes into an archive on this computer. `is_folder` also takes the top folder of
/// one. Looks at the disk only when the names speak for it.
pub fn is_in_local_archive(path: &VPath, is_folder: bool) -> bool {
    let found = path
        .as_local()
        .and_then(|_| archive::split(path, is_folder));
    found.is_some_and(|(at, _)| at.as_local().is_some_and(Path::is_file))
}

/// Whether a path can be opened as a folder: a real one, an archive, or a folder in an archive.
pub fn is_local_folder(path: &Path) -> bool {
    if path.is_dir() {
        return true;
    }
    let found = archive(&VPath::local(path), true, &Cancel::new());
    matches!(found, Ok(Some((archive, inner))) if archive.list(&inner).is_ok())
}

/// The archive that a path goes into, and the rest of the path. `None` for a plain path.
fn archive(
    path: &VPath,
    is_folder: bool,
    cancel: &Cancel,
) -> Result<Option<(Arc<Archive>, String)>, VfsError> {
    static OPEN: LazyLock<Shelf> = LazyLock::new(Shelf::default);
    let Some((at, inner)) = archive::split(path, is_folder) else {
        return Ok(None);
    };
    let file = local(&at)?;
    let about = match fs::metadata(file) {
        // A folder can have such a name too.
        Ok(about) if !about.is_file() => return Ok(None),
        about => about.map_err(|error| failed(file, error))?,
    };
    let version = Version {
        size: Some(about.len()),
        mtime_ns: modified(&about),
        etag: None,
    };
    let open = || open_path(file, u64::MAX, cancel);
    let found = OPEN.get(&at, &version, cancel, open)?;
    Ok(Some((found, inner)))
}

fn local(path: &VPath) -> Result<&Path, VfsError> {
    path.as_local()
        .ok_or_else(|| VfsErrorKind::Unsupported.into())
}

pub(crate) fn failed(path: &Path, error: io::Error) -> VfsError {
    VfsError {
        path: Some(VPath::local(path)),
        ..error.into()
    }
}

/// `None` for a file that has gone since the system listed it.
fn entry(item: &DirEntry, stats: bool) -> Option<Entry> {
    let file_type = item.file_type().ok()?;
    // Windows has already read them with the name.
    let own = (stats || cfg!(windows) || file_type.is_symlink())
        .then(|| item.metadata().ok())
        .flatten();
    let name = item.file_name();
    let stat = describe(&name, file_type, own, || item.path());
    Some(Entry {
        name: name.into(),
        stat,
    })
}

/// `own` is about the entry itself, also when that is a link.
fn describe(
    name: &OsStr,
    own_type: FileType,
    own: Option<Metadata>,
    path: impl Fn() -> std::path::PathBuf,
) -> Stat {
    let mut flags = EntryFlags::empty();
    if cfg!(unix) && name.as_encoded_bytes().starts_with(b".") {
        flags |= EntryFlags::HIDDEN;
    }
    if let Some(own) = &own {
        flags |= attributes(own) & (EntryFlags::HIDDEN | EntryFlags::SYSTEM);
    }
    let target = if own_type.is_symlink() {
        flags |= EntryFlags::SYMLINK;
        fs::metadata(path()).ok()
    } else {
        own
    };
    let file_type = target.as_ref().map_or(own_type, Metadata::file_type);
    let folder = file_type.is_dir();
    if let Some(target) = &target
        && !folder
    {
        flags |= attributes(target) & EntryFlags::PLACEHOLDER;
        if target.permissions().readonly() {
            flags |= EntryFlags::READ_ONLY;
        }
    }
    let kind = if folder {
        MediaKind::Folder
    } else if file_type.is_file() || file_type.is_symlink() {
        let name = name.to_string_lossy();
        let shared = is_shared_name(&name) && !flags.contains(EntryFlags::PLACEHOLDER);
        let head = shared.then(|| start_of(&path())).flatten();
        head.map_or_else(
            || MediaKind::from_name(&name),
            |head| MediaKind::from_start(&name, &head),
        )
    } else {
        MediaKind::Other
    };
    Stat {
        kind,
        size: target.as_ref().filter(|_| !folder).map(Metadata::len),
        mtime_ns: target.as_ref().and_then(modified),
        flags,
    }
}

/// The first bytes of a file on a disk of this computer. Over the network it would take a request for
/// each file.
fn start_of(path: &Path) -> Option<Vec<u8>> {
    if matches!(Volume::of(path), Volume::Network { .. }) {
        return None;
    }
    let mut head = Vec::new();
    let file = fs::File::open(path).ok()?;
    file.take(SNIFF_LEN as u64).read_to_end(&mut head).ok()?;
    Some(head)
}

#[cfg(windows)]
fn attributes(about: &Metadata) -> EntryFlags {
    use std::os::windows::fs::MetadataExt;

    const HIDDEN: u32 = 0x2;
    const SYSTEM: u32 = 0x4;
    // Offline, recall on open and recall on data access.
    const ELSEWHERE: u32 = 0x1000 | 0x4_0000 | 0x40_0000;
    let has = |bits: u32, flag| {
        if about.file_attributes() & bits != 0 {
            flag
        } else {
            EntryFlags::empty()
        }
    };
    has(HIDDEN, EntryFlags::HIDDEN)
        | has(SYSTEM, EntryFlags::SYSTEM)
        | has(ELSEWHERE, EntryFlags::PLACEHOLDER)
}

#[cfg(target_os = "macos")]
fn attributes(about: &Metadata) -> EntryFlags {
    use std::os::macos::fs::MetadataExt;

    const UF_HIDDEN: u32 = 0x8000;
    const SF_DATALESS: u32 = 0x4000_0000;
    let mut flags = EntryFlags::empty();
    flags.set(EntryFlags::HIDDEN, about.st_flags() & UF_HIDDEN != 0);
    flags.set(EntryFlags::PLACEHOLDER, about.st_flags() & SF_DATALESS != 0);
    flags
}

#[cfg(not(any(windows, target_os = "macos")))]
fn attributes(_: &Metadata) -> EntryFlags {
    EntryFlags::empty()
}

/// Nanoseconds since 1970, when they fit.
pub(crate) fn modified(about: &Metadata) -> Option<i64> {
    nanoseconds(about.modified().ok()?)
}

fn nanoseconds(time: SystemTime) -> Option<i64> {
    match time.duration_since(UNIX_EPOCH) {
        Ok(after) => i64::try_from(after.as_nanos()).ok(),
        Err(before) => i64::try_from(before.duration().as_nanos())
            .ok()
            .map(|before| -before),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_before_1970_are_negative() {
        let second = Duration::from_secs(1);
        assert_eq!(nanoseconds(UNIX_EPOCH + second), Some(1_000_000_000));
        assert_eq!(nanoseconds(UNIX_EPOCH - second), Some(-1_000_000_000));
    }
}
