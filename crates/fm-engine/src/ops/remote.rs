//! Copying, moving, renaming and deleting where a server takes part.
//!
//! A file from a server is written under a name of ours, and a later try goes on after the bytes
//! that are there. In the other direction the protocol does the same. While a server is away a
//! transfer waits for it. Everything else fails at once, since nobody knows whether a change was
//! done when its answer is missing.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{ErrorKind, Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use fm_core::{
    ByteSource, Cancel, Cause, EntryFlags, Location, MediaKind, PlaceId, Retry, SourceKey, VPath,
    Version, VfsError, VfsErrorKind,
};
use fm_vfs::{
    ListOpts, LocalStorage, Name, RemoteStorage, Stat, Storage, Upload, child, is_in_local_archive,
};

use super::rename::{at, failed, is_valid_name, move_to, patient};
use super::{Choice, Conflict, FileOp, FileProgress, FileReport, LOOK, OpCx, Transfer, trash};
use crate::remotes::Remotes;

mod handed;

pub(crate) use handed::Handed;

const BLOCK: usize = 1 << 20;
const QUIET: Duration = Duration::from_millis(500);
const TELL: Duration = Duration::from_millis(200);
/// Between two tries while a server is away.
const WAITS: [Duration; 3] = [
    Duration::from_secs(1),
    Duration::from_secs(3),
    Duration::from_secs(5),
];
/// Tries for failures that are not the network, such as a server that is busy.
const TRIES: usize = 8;
const NAMES: u32 = 10_000;

/// Whether an operation has something to do with a server or an archive.
pub(super) fn concerns(op: &FileOp) -> bool {
    let is_one = |at: &Location| at.place != PlaceId::LOCAL || is_in_local_archive(&at.path, false);
    let is_folder =
        |at: &Location| at.place != PlaceId::LOCAL || is_in_local_archive(&at.path, true);
    match op {
        FileOp::Trash { items } | FileOp::Delete { items } => items.iter().any(is_one),
        FileOp::Rename { item, .. } => is_one(item),
        FileOp::RenameMany { items } => items.iter().any(|(item, _)| is_one(item)),
        FileOp::NewFolder { parent, items, .. } => is_folder(parent) || items.iter().any(is_one),
        FileOp::Transfer { items, to, .. } => is_folder(to) || items.iter().any(is_one),
        FileOp::KeepOffline { folder } => is_one(folder),
        FileOp::HandOver { .. } => true,
        FileOp::Undo => false,
    }
}

pub(super) fn run(
    op: &FileOp,
    remotes: &Remotes,
    cx: &OpCx<'_>,
    report: &mut FileReport,
) -> Result<(), VfsError> {
    match op {
        // No server has one, so the interface asks whether they go for good.
        FileOp::Trash { items } => {
            for item in items {
                let kind = if item.place == PlaceId::LOCAL {
                    VfsErrorKind::ReadOnly
                } else {
                    VfsErrorKind::Unsupported
                };
                let error = Arc::new(kind.into());
                report.failed.push((item.clone(), error));
            }
            Ok(())
        }
        FileOp::Delete { items } => delete(items, remotes, cx, report),
        FileOp::Rename { item, name } => {
            let from = Side::of(item, remotes)?;
            rename(&from, name, cx, report)
        }
        FileOp::RenameMany { items } => {
            for (item, name) in items {
                if cx.cancel.is_cancelled() {
                    return Err(VfsErrorKind::Cancelled.into());
                }
                let from = Side::of(item, remotes);
                if let Err(error) = from.and_then(|from| rename(&from, name, cx, report)) {
                    report.failed.push((item.clone(), error.into()));
                }
            }
            Ok(())
        }
        FileOp::NewFolder {
            parent,
            name,
            items,
        } => new_folder(parent, name, items, remotes, cx, report),
        FileOp::Transfer { items, to, how } => {
            let to = Side::of(to, remotes)?;
            transfer(items, &to, *how, remotes, cx, report)
        }
        FileOp::KeepOffline { folder } => match Side::of(folder, remotes)? {
            Side::There(storage, root) => {
                let mut work = Work::new(Transfer::Copy, cx, report);
                let kept = work.keep(&storage, &root);
                if kept.is_err() {
                    storage.end_keeping(&root, None);
                }
                kept
            }
            Side::Here(_) | Side::Packed(_) => Err(VfsErrorKind::Unsupported.into()),
        },
        FileOp::HandOver { items, most } => handed::hand_over(items, *most, remotes, cx, report),
        FileOp::Undo => Err(VfsErrorKind::Unsupported.into()),
    }
}

/// A file or a folder on this computer, on a server, or in an archive on this computer.
#[derive(Clone)]
enum Side {
    Here(PathBuf),
    There(Arc<RemoteStorage>, VPath),
    Packed(VPath),
}

#[derive(Clone, Copy)]
struct Found {
    is_folder: bool,
    is_link: bool,
    size: u64,
    mtime_ns: Option<i64>,
}

impl From<Stat> for Found {
    fn from(stat: Stat) -> Self {
        Self {
            is_folder: stat.kind == MediaKind::Folder,
            is_link: stat.flags.contains(EntryFlags::SYMLINK),
            size: stat.size.unwrap_or_default(),
            mtime_ns: stat.mtime_ns,
        }
    }
}

impl From<&fs::Metadata> for Found {
    fn from(about: &fs::Metadata) -> Self {
        let modified = about.modified().ok();
        let since = modified.and_then(|time| time.duration_since(SystemTime::UNIX_EPOCH).ok());
        Self {
            is_folder: about.is_dir(),
            is_link: about.is_symlink(),
            size: about.len(),
            mtime_ns: since.and_then(|since| i64::try_from(since.as_nanos()).ok()),
        }
    }
}

impl Found {
    fn version(&self) -> Version {
        Version {
            size: Some(self.size),
            mtime_ns: self.mtime_ns,
            etag: None,
        }
    }

    /// Servers keep whole seconds, and some disks only every second one.
    fn is_same(&self, other: &Self) -> bool {
        const APART: u64 = 2_000_000_000;
        let near = |a: i64, b: i64| a.abs_diff(b) <= APART;
        !self.is_folder
            && !other.is_folder
            && self.size == other.size
            && matches!((self.mtime_ns, other.mtime_ns), (Some(a), Some(b)) if near(a, b))
    }
}

impl Side {
    fn of(location: &Location, remotes: &Remotes) -> Result<Self, VfsError> {
        if location.member.is_some() {
            return Err(VfsErrorKind::Unsupported.into());
        }
        if location.place == PlaceId::LOCAL {
            if is_in_local_archive(&location.path, true) {
                return Ok(Self::Packed(location.path.clone()));
            }
            let path = location.path.as_local().ok_or(VfsErrorKind::Unsupported)?;
            return Ok(Self::Here(path.to_owned()));
        }
        let storage = remotes.storage_of(location);
        let storage = storage.ok_or_else(|| VfsError {
            place: location.place,
            ..VfsErrorKind::Offline.into()
        })?;
        Ok(Self::There(storage, location.path.clone()))
    }

    /// Nothing in an archive can be changed.
    fn is_packed(&self) -> bool {
        match self {
            Self::Here(_) => false,
            Self::There(storage, path) => storage.is_in_archive(path, false),
            Self::Packed(_) => true,
        }
    }

    fn location(&self) -> Location {
        match self {
            Self::Here(path) => at(path),
            Self::Packed(path) => Location {
                place: PlaceId::LOCAL,
                path: path.clone(),
                member: None,
            },
            Self::There(storage, path) => Location {
                place: storage.place(),
                path: path.clone(),
                member: None,
            },
        }
    }

    /// `None` for the top of a disk or a server.
    fn name(&self) -> Option<String> {
        let name = match self {
            Self::Here(path) => path.file_name()?.to_string_lossy().into_owned(),
            Self::Packed(path) => {
                let name = path.as_local()?.file_name()?;
                name.to_string_lossy().into_owned()
            }
            Self::There(_, path) => {
                let name = path.as_bytes().rsplit(|byte| *byte == b'/').next()?;
                String::from_utf8_lossy(name).into_owned()
            }
        };
        (!name.is_empty()).then_some(name)
    }

    fn parent(&self) -> Self {
        match self {
            Self::Here(path) => Self::Here(path.parent().unwrap_or(path).to_owned()),
            Self::Packed(path) => {
                let folder = path.as_local().and_then(Path::parent);
                Self::Packed(folder.map_or_else(|| path.clone(), VPath::local))
            }
            Self::There(storage, path) => {
                let path = path.as_bytes();
                let end = path.iter().rposition(|byte| *byte == b'/').unwrap_or(0);
                Self::There(Arc::clone(storage), VPath::remote(&path[..end.max(1)]))
            }
        }
    }

    /// With a name that this side allows. The name can come from a server, so it must not lead to
    /// another folder.
    fn child(&self, name: &str) -> Result<Self, VfsError> {
        match self {
            Self::Here(path) => {
                let name = allowed_here(name);
                if !is_valid_name(&name) {
                    return Err(VfsErrorKind::NameNotAllowed.into());
                }
                Ok(Self::Here(path.join(name)))
            }
            Self::Packed(_) => Err(VfsErrorKind::ReadOnly.into()),
            Self::There(storage, path) => {
                if matches!(name, "" | "." | "..") || name.contains(['/', '\0']) {
                    return Err(VfsErrorKind::NameNotAllowed.into());
                }
                Ok(Self::There(Arc::clone(storage), child(path, name)))
            }
        }
    }

    fn is_same_server(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::There(one, _), Self::There(other, _)) => one.place() == other.place(),
            _ => false,
        }
    }

    /// What is there, if anything.
    fn look(&self, cancel: &Cancel) -> Result<Option<Found>, VfsError> {
        match self {
            Self::Here(path) => match fs::symlink_metadata(path) {
                Ok(about) => Ok(Some(Found::from(&about))),
                Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
                Err(error) => Err(failed(path, error)),
            },
            Self::Packed(path) => match LocalStorage.stat(path, cancel) {
                Ok(stat) => Ok(Some(stat.into())),
                Err(error) if error.kind == VfsErrorKind::NotFound => Ok(None),
                Err(error) => Err(error),
            },
            Self::There(storage, path) => match storage.stat(path, cancel) {
                Ok(stat) => Ok(Some(stat.into())),
                Err(error) if error.kind == VfsErrorKind::NotFound => Ok(None),
                // A folder into which one may write without seeing what is there. The server then
                // looks for a free name itself.
                Err(error) if error.kind == VfsErrorKind::PermissionDenied => Ok(None),
                Err(error) => Err(error),
            },
        }
    }

    /// What is in a folder.
    fn inside(&self, cancel: &Cancel) -> Result<Vec<(Self, Found)>, VfsError> {
        match self {
            Self::Here(path) => {
                let wrong = |error| failed(path, error);
                let mut all = Vec::new();
                for entry in fs::read_dir(path).map_err(wrong)? {
                    let path = entry.map_err(wrong)?.path();
                    let about = fs::symlink_metadata(&path).map_err(wrong)?;
                    all.push((Self::Here(path), Found::from(&about)));
                }
                Ok(all)
            }
            Self::Packed(folder) => {
                let mut all = Vec::new();
                LocalStorage.list(folder, ListOpts { stats: true }, cancel, &mut |page| {
                    all.extend(page.entries.into_iter().map(|entry| {
                        let path = child(folder, &entry.name.display());
                        (Self::Packed(path), entry.stat.into())
                    }));
                    Ok(())
                })?;
                Ok(all)
            }
            Self::There(storage, folder) => {
                let mut all = Vec::new();
                storage.list(folder, ListOpts { stats: true }, cancel, &mut |page| {
                    for entry in page.entries {
                        let Some(path) = below(folder, &entry.name) else {
                            continue;
                        };
                        all.push((Self::There(Arc::clone(storage), path), entry.stat.into()));
                    }
                    Ok(())
                })?;
                Ok(all)
            }
        }
    }

    fn make_folder(&self, cancel: &Cancel) -> Result<(), VfsError> {
        match self {
            Self::Here(path) => fs::create_dir(path).map_err(|error| failed(path, error)),
            Self::There(storage, path) => storage.make_folder(path, cancel),
            Self::Packed(_) => Err(VfsErrorKind::ReadOnly.into()),
        }
    }

    /// `a (2).jpg` and so on, the first that is not there.
    fn free(&self, is_folder: bool, cancel: &Cancel) -> Result<Self, VfsError> {
        let name = self.name().ok_or(VfsErrorKind::NameNotAllowed)?;
        let folder = self.parent();
        let (stem, extension) = match name.rsplit_once('.') {
            Some((stem, extension)) if !is_folder && !stem.is_empty() => (stem, Some(extension)),
            _ => (&*name, None),
        };
        for number in 2..NAMES {
            let name = match extension {
                Some(extension) => format!("{stem} ({number}).{extension}"),
                None => format!("{stem} ({number})"),
            };
            let free = folder.child(&name)?;
            if free.look(cancel)?.is_none() {
                return Ok(free);
            }
        }
        Err(VfsErrorKind::AlreadyExists.into())
    }
}

/// A name from a server with the characters that this system does not allow replaced.
fn allowed_here(name: &str) -> String {
    if !cfg!(windows) {
        return name.to_owned();
    }
    let is_wrong = |c: char| c < ' ' || "<>:\"/\\|?*".contains(c);
    let mut name: String = name
        .chars()
        .map(|c| if is_wrong(c) { '_' } else { c })
        .collect();
    if name.ends_with(['.', ' ']) && !matches!(&*name, "." | "..") {
        name.pop();
        name.push('_');
    }
    if !is_valid_name(&name) && !matches!(&*name, "" | "." | "..") {
        // `CON.jpg` and the like.
        name.insert(0, '_');
    }
    name
}

fn touched(report: &mut FileReport, path: &Side) {
    let folder = path.parent().location();
    if !report.folders.contains(&folder) {
        report.folders.push(folder);
    }
}

/// Without the files that go along with a folder of the list.
fn outermost(items: &[Location]) -> Vec<&Location> {
    let mut chosen: Vec<&Location> = Vec::new();
    let is_inside = |item: &Location, folder: &Location| {
        let (item_path, folder_path) = (item.path.as_bytes(), folder.path.as_bytes());
        item.place == folder.place
            && item_path
                .strip_prefix(folder_path)
                .is_some_and(|rest| rest.starts_with(b"/") || rest.starts_with(b"\\"))
    };
    for item in items {
        let goes_along = items.iter().any(|folder| is_inside(item, folder));
        if !goes_along && !chosen.contains(&item) {
            chosen.push(item);
        }
    }
    chosen
}

fn delete(
    items: &[Location],
    remotes: &Remotes,
    cx: &OpCx<'_>,
    report: &mut FileReport,
) -> Result<(), VfsError> {
    let items = outermost(items);
    let mut told = Instant::now();
    for (index, item) in items.iter().enumerate() {
        if cx.cancel.is_cancelled() {
            return Err(VfsErrorKind::Cancelled.into());
        }
        if told.elapsed() > LOOK * 2 {
            told = Instant::now();
            cx.progress(FileProgress {
                done: index as u32,
                total: items.len() as u32,
                ..FileProgress::default()
            });
        }
        let gone = Side::of(item, remotes).and_then(|side| {
            touched(report, &side);
            let (storage, path) = match &side {
                Side::There(storage, path) => (storage, path),
                Side::Packed(_) => return Err(VfsErrorKind::ReadOnly.into()),
                Side::Here(_) => return Err(VfsErrorKind::Unsupported.into()),
            };
            // The top of a server is no folder that anybody means to delete.
            side.name().ok_or(VfsErrorKind::NameNotAllowed)?;
            storage.remove(path, true, cx.cancel)
        });
        match gone {
            Ok(()) => report.gone.push((*item).clone()),
            Err(error) if error.kind == VfsErrorKind::Cancelled => return Err(error),
            Err(error) => report.failed.push(((*item).clone(), error.into())),
        }
    }
    Ok(())
}

fn rename(from: &Side, name: &str, cx: &OpCx<'_>, report: &mut FileReport) -> Result<(), VfsError> {
    if from.name().is_none() {
        return Err(VfsErrorKind::NameNotAllowed.into());
    }
    if from.name().as_deref() == Some(name) {
        return Ok(());
    }
    let to = from.parent().child(name)?;
    let (Side::There(storage, old), Side::There(_, new)) = (from, &to) else {
        return Err(VfsErrorKind::Unsupported.into());
    };
    storage.rename(old, new, cx.cancel)?;
    report.moved.push((from.location(), to.location()));
    touched(report, from);
    Ok(())
}

fn new_folder(
    parent: &Location,
    name: &str,
    items: &[Location],
    remotes: &Remotes,
    cx: &OpCx<'_>,
    report: &mut FileReport,
) -> Result<(), VfsError> {
    let parent = Side::of(parent, remotes)?;
    let mut number = 1;
    let folder = loop {
        let folder = match number {
            1 => parent.child(name)?,
            _ => parent.child(&format!("{name} ({number})"))?,
        };
        match folder.make_folder(cx.cancel) {
            Ok(()) => break folder,
            Err(error) if error.kind == VfsErrorKind::AlreadyExists && number < NAMES => {
                number += 1;
            }
            Err(error) => return Err(error),
        }
    };
    report.created.push(folder.location());
    touched(report, &folder);
    if items.is_empty() {
        return Ok(());
    }
    transfer(items, &folder, Transfer::Move, remotes, cx, report)
}

fn transfer(
    items: &[Location],
    to: &Side,
    how: Transfer,
    remotes: &Remotes,
    cx: &OpCx<'_>,
    report: &mut FileReport,
) -> Result<(), VfsError> {
    if let Side::There(storage, path) = to
        && storage.is_read_only()
    {
        return Err(VfsError {
            place: storage.place(),
            path: Some(path.clone()),
            ..VfsErrorKind::ReadOnly.into()
        });
    }
    let mut work = Work::new(how, cx, report);
    let items: Vec<(&Location, Side)> = outermost(items)
        .into_iter()
        .map(|item| Ok((item, Side::of(item, remotes)?)))
        .collect::<Result<_, VfsError>>()?;
    if how == Transfer::Move {
        for (item, side) in &items {
            let is_read_only = match side {
                Side::There(storage, _) => storage.is_read_only(),
                _ => false,
            };
            if is_read_only || side.is_packed() {
                return Err(VfsError {
                    place: item.place,
                    path: Some(item.path.clone()),
                    ..VfsErrorKind::ReadOnly.into()
                });
            }
        }
    }
    let mut found = Vec::new();
    for (item, side) in items {
        match work.wait(|cx| side.look(cx.cancel)) {
            Ok(Some(about)) => found.push((item, side, about)),
            Ok(None) => {
                let error = Arc::new(VfsErrorKind::NotFound.into());
                work.report.failed.push((item.clone(), error));
            }
            Err(error) if is_over(&error) => return Err(error),
            Err(error) => work.report.failed.push((item.clone(), error.into())),
        }
    }
    for (_, side, about) in &found {
        work.count(side, about, to)?;
    }
    for (item, side, about) in found {
        let name = side.name().ok_or(VfsErrorKind::NameNotAllowed);
        let wanted = name
            .map_err(VfsError::from)
            .and_then(|name| to.child(&name));
        match wanted.and_then(|wanted| work.place(&side, &about, &wanted)) {
            Ok(Some(new)) => match how {
                Transfer::Copy => work.report.created.push(new.location()),
                Transfer::Move => {
                    let moved = (item.clone(), new.location());
                    work.report.moved.push(moved);
                }
            },
            Ok(None) => {}
            Err(error) if is_over(&error) => return Err(error),
            Err(error) => work.report.failed.push((item.clone(), error.into())),
        }
    }
    Ok(())
}

fn is_over(error: &VfsError) -> bool {
    matches!(
        error.kind,
        VfsErrorKind::Cancelled | VfsErrorKind::NoSpace | VfsErrorKind::ReadOnly
    )
}

struct Work<'a, 'b> {
    cx: &'a OpCx<'b>,
    report: &'a mut FileReport,
    how: Transfer,
    state: FileProgress,
    begun: Instant,
    told: Option<Instant>,
    for_all: Option<Choice>,
}

/// A name in a folder of a server.
fn below(folder: &VPath, name: &Name) -> Option<VPath> {
    match name {
        Name::Text(name) => Some(child(folder, name)),
        Name::Bytes(name) => {
            let folder = folder.as_bytes();
            let folder = folder.strip_suffix(b"/").unwrap_or(folder);
            Some(VPath::remote([folder, b"/", name].concat()))
        }
        Name::Native(_) => None,
    }
}

impl<'a, 'b> Work<'a, 'b> {
    fn new(how: Transfer, cx: &'a OpCx<'b>, report: &'a mut FileReport) -> Self {
        Self {
            cx,
            report,
            how,
            state: FileProgress::default(),
            begun: Instant::now(),
            told: None,
            for_all: None,
        }
    }

    /// Brings everything below `root` to its place on this computer. What is there already stays.
    fn keep(&mut self, storage: &Arc<RemoteStorage>, root: &VPath) -> Result<(), VfsError> {
        storage.keep_folder(root)?;
        let mut belongs = HashSet::new();
        let mut files = Vec::new();
        let mut folders = vec![root.clone()];
        let mut is_whole = true;
        while let Some(folder) = folders.pop() {
            self.check()?;
            let listed = self.wait(|cx| {
                let mut all = Vec::new();
                storage.list(&folder, ListOpts { stats: true }, cx.cancel, &mut |page| {
                    all.extend(page.entries);
                    Ok(())
                })?;
                Ok(all)
            });
            let entries = match listed {
                Ok(entries) => entries,
                Err(error) if is_over(&error) || folder == *root => return Err(error),
                Err(error) => {
                    is_whole = false;
                    self.fail(storage, folder, error);
                    continue;
                }
            };
            belongs.insert(storage.keep_listing(root, &folder, &entries)?);
            for entry in entries {
                let Some(path) = below(&folder, &entry.name) else {
                    continue;
                };
                if entry.stat.kind != MediaKind::Folder {
                    let about = Found::from(entry.stat);
                    self.state.total += 1;
                    self.state.bytes_left += about.size;
                    files.push((path, about));
                } else if !entry.stat.flags.contains(EntryFlags::SYMLINK) {
                    // A link could lead back to where it is.
                    folders.push(path);
                }
            }
        }
        for (path, about) in files {
            self.check()?;
            let left = self.state.bytes_left.saturating_sub(about.size);
            let to = storage.keep_path(root, &path, &about.version());
            let to = to.ok_or(VfsErrorKind::Unsupported)?;
            belongs.insert(to.clone());
            let is_there = fs::metadata(&to).is_ok_and(|there| there.len() == about.size);
            let kept = if is_there {
                Ok(())
            } else {
                let part = to.with_extension("part");
                self.fill(&**storage, &path, &about, &part)
                    .and_then(|()| fs::rename(&part, &to).map_err(|error| failed(&to, error)))
            };
            match kept {
                Ok(()) => self
                    .report
                    .created
                    .push(Side::There(Arc::clone(storage), path).location()),
                Err(error) if is_over(&error) => return Err(error),
                Err(error) => self.fail(storage, path, error),
            }
            self.done(left);
        }
        storage.end_keeping(root, is_whole.then_some(&belongs));
        Ok(())
    }

    fn fail(&mut self, storage: &Arc<RemoteStorage>, path: VPath, error: VfsError) {
        let at = Side::There(Arc::clone(storage), path).location();
        self.report.failed.push((at, error.into()));
    }

    fn tell(&mut self, at_once: bool) {
        let is_due = self.told.is_none_or(|told| told.elapsed() >= TELL);
        if at_once || is_due && self.begun.elapsed() >= QUIET {
            self.told = Some(Instant::now());
            self.cx.progress(self.state.clone());
        }
    }

    /// Does something that can be repeated, and waits as long as the server is away.
    fn wait<T>(
        &mut self,
        mut work: impl FnMut(&OpCx<'b>) -> Result<T, VfsError>,
    ) -> Result<T, VfsError> {
        let mut tries = 0;
        let result = loop {
            match work(self.cx) {
                Err(error) => {
                    if let Err(error) = self.pause(error, &mut tries) {
                        break Err(error);
                    }
                }
                result => break result,
            }
        };
        self.goes_on();
        result
    }

    /// Waits before the next try, or gives the error back when there should be none.
    fn pause(&mut self, error: VfsError, tries: &mut usize) -> Result<(), VfsError> {
        let again = match error.kind.retry() {
            Retry::AfterReconnect => true,
            // With a reason of its own the server will say the same again.
            Retry::Soon => *tries < TRIES && !matches!(Cause::of(&error), Some(Cause::Said(_))),
            _ => false,
        };
        if !again {
            return Err(error);
        }
        tracing::debug!(%error, tries, "a transfer waits for its server");
        self.state.waits = true;
        self.tell(true);
        let until = Instant::now() + WAITS[(*tries).min(WAITS.len() - 1)];
        *tries += 1;
        while Instant::now() < until {
            self.check()?;
            thread::sleep(LOOK);
        }
        Ok(())
    }

    fn goes_on(&mut self) {
        if std::mem::take(&mut self.state.waits) {
            self.tell(true);
        }
    }

    fn check(&self) -> Result<(), VfsError> {
        if self.cx.cancel.is_cancelled() {
            Err(VfsErrorKind::Cancelled.into())
        } else {
            Ok(())
        }
    }

    /// The server can do it without sending the files here.
    fn is_short(&self, from: &Side, to: &Side) -> bool {
        self.how == Transfer::Move && from.is_same_server(to)
    }

    /// How much there is to do. What cannot be read shows up later.
    fn count(&mut self, side: &Side, about: &Found, to: &Side) -> Result<(), VfsError> {
        self.check()?;
        if !about.is_folder || self.is_short(side, to) {
            self.state.total += 1;
            if !self.is_short(side, to) {
                self.state.bytes_left += about.size;
            }
            return Ok(());
        }
        let inside = match self.wait(|cx| side.inside(cx.cancel)) {
            Err(error) if is_over(&error) => return Err(error),
            inside => inside.unwrap_or_default(),
        };
        for (below, about) in inside {
            self.count(&below, &about, to)?;
        }
        Ok(())
    }

    fn done(&mut self, left: u64) {
        self.state.bytes_left = left;
        self.state.done += 1;
        self.state.total = self.state.total.max(self.state.done);
        self.tell(false);
    }

    /// Puts a file or a folder to `wanted` and asks when something is there. Returns the new place,
    /// or `None` when it or a part of it has stayed.
    fn place(
        &mut self,
        from: &Side,
        about: &Found,
        wanted: &Side,
    ) -> Result<Option<Side>, VfsError> {
        if about.is_link && matches!(from, Side::Here(_)) {
            let Side::Here(path) = from else {
                return Ok(None);
            };
            // The file behind it. A folder could lead back to where it is.
            let target = fs::metadata(path).map_err(|error| failed(path, error))?;
            if target.is_dir() {
                return Err(VfsErrorKind::Unsupported.into());
            }
        }
        let mut to = wanted.clone();
        let mut tries = 0;
        loop {
            self.check()?;
            let mut replace = false;
            if let Some(old) = self.wait(|cx| to.look(cx.cancel))? {
                if from.location() == to.location() {
                    match self.how {
                        Transfer::Move => return Ok(None),
                        // A copy beside its original gets another name without a question.
                        Transfer::Copy => {
                            to = self.wait(|cx| to.free(about.is_folder, cx.cancel))?;
                            continue;
                        }
                    }
                }
                if about.is_folder && old.is_folder {
                    let is_whole = self.contents(from, &to)?;
                    self.leave(from, is_whole)?;
                    return Ok(is_whole.then_some(to));
                }
                // An earlier run of this transfer has brought it.
                if self.cx.goes_on && about.is_same(&old) {
                    let left = self.state.bytes_left.saturating_sub(about.size);
                    if self.how == Transfer::Move {
                        self.take_away(from, about)?;
                    }
                    self.done(left);
                    return Ok(Some(to));
                }
                // The place that copyparty keeps for an upload that is not finished.
                let is_begun = self.cx.goes_on && tries == 0 && old.size == 0 && about.size > 0;
                let is_begun = is_begun && !old.is_folder && matches!(to, Side::There(..));
                let choice = if is_begun {
                    Choice::Replace
                } else {
                    self.choose(from, &to)?
                };
                match choice {
                    Choice::Skip => {
                        let left = self.state.bytes_left.saturating_sub(about.size);
                        self.done(left);
                        return Ok(None);
                    }
                    Choice::KeepBoth => {
                        to = self.wait(|cx| wanted.free(about.is_folder, cx.cancel))?;
                    }
                    // Only a file makes room for a file.
                    Choice::Replace if about.is_folder || old.is_folder => {
                        return Err(VfsErrorKind::AlreadyExists.into());
                    }
                    Choice::Replace => replace = true,
                }
            }
            let put = if about.is_folder {
                self.folder(from, about, &to)
            } else {
                self.file(from, about, &to, replace).map(Some)
            };
            match put {
                Err(error) if error.kind == VfsErrorKind::AlreadyExists && tries < 10 => {
                    // Somebody was faster.
                    tries += 1;
                }
                result => return result,
            }
        }
    }

    fn choose(&mut self, from: &Side, to: &Side) -> Result<Choice, VfsError> {
        if let Some(choice) = self.for_all {
            return Ok(choice);
        }
        let answer = self.cx.ask(Conflict {
            from: from.location(),
            to: to.location(),
            companions: Vec::new(),
        })?;
        if answer.for_all {
            self.for_all = Some(answer.choice);
        }
        Ok(answer.choice)
    }

    /// `None` when a part of it has stayed.
    fn folder(&mut self, from: &Side, about: &Found, to: &Side) -> Result<Option<Side>, VfsError> {
        if let (Side::There(storage, old), Side::There(_, new)) = (from, to)
            && from.is_same_server(to)
        {
            // Into itself.
            if new.as_bytes().starts_with(&[old.as_bytes(), b"/"].concat()) {
                return Err(VfsErrorKind::NameNotAllowed.into());
            }
            if self.how == Transfer::Move {
                storage.rename(old, new, self.cx.cancel)?;
                touched(self.report, from);
                touched(self.report, to);
                let left = self.state.bytes_left;
                self.done(left);
                return Ok(Some(to.clone()));
            }
        }
        if let (Side::Here(from), Side::Here(to)) = (from, to)
            && to.starts_with(from)
        {
            return Err(VfsErrorKind::NameNotAllowed.into());
        }
        debug_assert!(about.is_folder);
        self.wait(|cx| to.make_folder(cx.cancel))?;
        touched(self.report, to);
        let is_whole = self.contents(from, to)?;
        self.leave(from, is_whole)?;
        Ok(is_whole.then(|| to.clone()))
    }

    fn contents(&mut self, from: &Side, to: &Side) -> Result<bool, VfsError> {
        let mut is_whole = true;
        for (below, about) in self.wait(|cx| from.inside(cx.cancel))? {
            let name = below.name().ok_or(VfsErrorKind::NameNotAllowed);
            let wanted = name
                .map_err(VfsError::from)
                .and_then(|name| to.child(&name));
            match wanted.and_then(|wanted| self.place(&below, &about, &wanted)) {
                Ok(new) => is_whole &= new.is_some(),
                Err(error) if is_over(&error) => return Err(error),
                Err(error) => {
                    is_whole = false;
                    self.report.failed.push((below.location(), error.into()));
                }
            }
        }
        Ok(is_whole)
    }

    /// Takes the folder away that has moved. Only an empty one goes.
    fn leave(&mut self, from: &Side, is_whole: bool) -> Result<(), VfsError> {
        if self.how == Transfer::Copy || !is_whole {
            return Ok(());
        }
        touched(self.report, from);
        match from {
            Side::Packed(_) => Err(VfsErrorKind::ReadOnly.into()),
            Side::Here(path) => fs::remove_dir(path).map_err(|error| failed(path, error)),
            Side::There(storage, path) => {
                if from.inside(self.cx.cancel)?.is_empty() {
                    storage.remove(path, true, self.cx.cancel)
                } else {
                    Ok(())
                }
            }
        }
    }

    fn file(
        &mut self,
        from: &Side,
        about: &Found,
        to: &Side,
        replace: bool,
    ) -> Result<Side, VfsError> {
        let left = self.state.bytes_left;
        let new = match (from, to) {
            (Side::There(storage, old), Side::There(_, new)) if from.is_same_server(to) => {
                self.on_server(from, storage, old, new, about, replace)?
            }
            (Side::There(storage, path), Side::Here(target)) => {
                self.download(&**storage, path, about, target, replace)?;
                if self.how == Transfer::Move {
                    self.take_away(from, about)?;
                }
                to.clone()
            }
            (Side::Packed(path), Side::Here(target)) => {
                self.download(&LocalStorage, path, about, target, replace)?;
                to.clone()
            }
            (_, Side::There(storage, target)) => {
                let new = self.upload(from, about, storage, target, replace)?;
                if self.how == Transfer::Move {
                    self.take_away(from, about)?;
                }
                new
            }
            (_, Side::Packed(_)) => return Err(VfsErrorKind::ReadOnly.into()),
            (Side::Here(_), Side::Here(_)) => return Err(VfsErrorKind::Unsupported.into()),
        };
        touched(self.report, to);
        if self.how == Transfer::Move {
            touched(self.report, from);
        }
        let short = self.is_short(from, to);
        self.done(if short {
            left
        } else {
            left.saturating_sub(about.size)
        });
        Ok(new)
    }

    /// From one folder of a server to another one.
    fn on_server(
        &mut self,
        from: &Side,
        storage: &Arc<RemoteStorage>,
        old: &VPath,
        new: &VPath,
        about: &Found,
        replace: bool,
    ) -> Result<Side, VfsError> {
        let cancel = self.cx.cancel;
        if replace {
            storage.remove(new, false, cancel)?;
        }
        let done = match self.how {
            Transfer::Move => storage.rename(old, new, cancel),
            Transfer::Copy => storage.copy(old, new, cancel),
        };
        match done {
            Ok(()) => Ok(Side::There(Arc::clone(storage), new.clone())),
            Err(error) if error.kind == VfsErrorKind::Unsupported && self.how == Transfer::Copy => {
                self.upload(from, about, storage, new, false)
            }
            Err(error) => Err(error),
        }
    }

    /// Removes the original of a copy. A local one stays when somebody has written to it.
    fn take_away(&self, from: &Side, then: &Found) -> Result<(), VfsError> {
        match from {
            Side::Here(path) => {
                let Ok(now) = fs::symlink_metadata(path) else {
                    return Ok(());
                };
                let now = Found::from(&now);
                if now.size != then.size || now.mtime_ns != then.mtime_ns {
                    return Err(VfsErrorKind::Busy.into());
                }
                patient(self.cx, || {
                    fs::remove_file(path).map_err(|error| failed(path, error))
                })
            }
            Side::There(storage, path) => storage.remove(path, false, self.cx.cancel),
            Side::Packed(_) => Err(VfsErrorKind::ReadOnly.into()),
        }
    }

    fn download(
        &mut self,
        storage: &dyn Storage,
        path: &VPath,
        about: &Found,
        to: &Path,
        replace: bool,
    ) -> Result<(), VfsError> {
        let part = part(storage, path, about, to.parent().unwrap_or(to));
        let filled = self.fill(storage, path, about, &part);
        let settled = filled.and_then(|()| {
            if replace {
                match patient(self.cx, || trash::put(to)) {
                    Ok(_) => {}
                    // The user has agreed that it goes, and its drive has no trash.
                    Err(error) if error.kind == VfsErrorKind::Unsupported => {
                        return patient(self.cx, || {
                            fs::rename(&part, to).map_err(|error| failed(to, error))
                        });
                    }
                    Err(error) if error.kind == VfsErrorKind::NotFound => {}
                    Err(error) => return Err(error),
                }
            }
            patient(self.cx, || move_to(&part, to))
        });
        if let Err(error) = &settled {
            let waits = error.kind == VfsErrorKind::Cancelled && !self.cx.is_given_up();
            // The next try can use it.
            if !waits && error.kind != VfsErrorKind::AlreadyExists {
                let _ = fs::remove_file(&part);
            }
        }
        settled
    }

    fn fill(
        &mut self,
        storage: &dyn Storage,
        path: &VPath,
        about: &Found,
        part: &Path,
    ) -> Result<(), VfsError> {
        let wrong = |error| failed(part, error);
        let version = about.version();
        let source = storage.open_ranged(path, Some(&version), self.cx.cancel)?;
        let mut options = File::options();
        let file = options.create(true).truncate(false).write(true).open(part);
        let mut file = file.map_err(wrong)?;
        let there = file.metadata().map_err(wrong)?.len();
        // The last block may not have come to the disk as a whole.
        let mut offset = if there > about.size {
            0
        } else {
            (there / BLOCK as u64).saturating_sub(1) * BLOCK as u64
        };
        file.set_len(offset).map_err(wrong)?;
        file.seek(SeekFrom::Start(offset)).map_err(wrong)?;
        let left = self.state.bytes_left;
        let mut block = vec![0; BLOCK];
        while offset < about.size {
            self.check()?;
            let len = (about.size - offset).min(BLOCK as u64) as usize;
            let block = &mut block[..len];
            let read = self.wait(|cx| source.read_at(offset, block, cx.cancel))?;
            if read == 0 {
                return Err(VfsErrorKind::Changed.into());
            }
            file.write_all(&block[..read]).map_err(wrong)?;
            offset += read as u64;
            self.state.bytes_left = left.saturating_sub(offset);
            self.tell(false);
        }
        let mut date = about.mtime_ns;
        // A listing made for people has no seconds, and of an older file only the day.
        if date.is_some_and(|date| date % 60_000_000_000 == 0) {
            let exact = storage.stat(path, self.cx.cancel).ok();
            date = exact.and_then(|exact| exact.mtime_ns).or(date);
        }
        if let Some(modified) = date.and_then(|ns| u64::try_from(ns).ok()) {
            // Some drives do not know it, and the contents count more.
            let _ = file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_nanos(modified));
        }
        file.sync_all().map_err(wrong)?;
        self.state.bytes_left = left;
        Ok(())
    }

    fn upload(
        &mut self,
        from: &Side,
        about: &Found,
        storage: &Arc<RemoteStorage>,
        to: &VPath,
        replace: bool,
    ) -> Result<Side, VfsError> {
        let version = about.version();
        let (file, size, mtime_ns): (Arc<dyn ByteSource>, _, _) = match from {
            Side::Here(path) => {
                let disk = Disk::open(path)?;
                let found = disk.found;
                (Arc::new(disk), found.size, found.mtime_ns)
            }
            Side::There(storage, path) => {
                let file = storage.open_ranged(path, Some(&version), self.cx.cancel)?;
                (file, about.size, about.mtime_ns)
            }
            Side::Packed(path) => {
                let file = LocalStorage.open_ranged(path, Some(&version), self.cx.cancel)?;
                (file, about.size, about.mtime_ns)
            }
        };
        let upload = Upload {
            to,
            file: &*file,
            size,
            mtime_ns,
            replace,
        };
        let left = self.state.bytes_left;
        let cancel = self.cx.cancel;
        let (mut tries, mut most) = (0, 0);
        let result = loop {
            let mut sent = |sent: u64| {
                self.state.bytes_left = left.saturating_sub(sent);
                self.state.waits = false;
                if sent > most {
                    (tries, most) = (0, sent);
                }
                self.tell(false);
            };
            match storage.upload(&upload, cancel, &mut sent) {
                Err(error) => {
                    if let Err(error) = self.pause(error, &mut tries) {
                        break Err(error);
                    }
                }
                result => break result,
            }
        };
        self.goes_on();
        if let Err(error) = &result
            && (error.kind != VfsErrorKind::Cancelled || self.cx.is_given_up())
        {
            storage.abandon(&upload);
        }
        self.state.bytes_left = left;
        Ok(Side::There(Arc::clone(storage), result?))
    }
}

/// The same name for the same file, so that a later try finds it.
fn part(storage: &dyn Storage, path: &VPath, about: &Found, folder: &Path) -> PathBuf {
    let from = Location {
        place: storage.place(),
        path: path.clone(),
        member: None,
    };
    let version = about.version();
    let key = SourceKey::new(b"download", &from, &version);
    let name: String = key.0[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    folder.join(format!(".fastmedia-{name}.part"))
}

/// Removes what cancelled downloads have left in a folder.
#[cfg(feature = "net")]
pub(crate) fn remove_parts(folder: &Path) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let part = name.to_str().and_then(|name| {
            let name = name.strip_prefix(".fastmedia-")?;
            name.strip_suffix(".part")
        });
        let is_ours = |part: &str| part.len() == 16 && part.bytes().all(|c| c.is_ascii_hexdigit());
        if part.is_some_and(is_ours)
            && let Err(error) = fs::remove_file(entry.path())
        {
            tracing::debug!(%error, "a part of a download stays");
        }
    }
}

/// A local file that is sent piece by piece.
struct Disk {
    file: Mutex<File>,
    found: Found,
    version: Version,
}

impl Disk {
    fn open(path: &Path) -> Result<Self, VfsError> {
        let wrong = |error| failed(path, error);
        // A pipe or a device would never end.
        if !fs::metadata(path).map_err(wrong)?.is_file() {
            return Err(VfsErrorKind::Unsupported.into());
        }
        let file = File::open(path).map_err(wrong)?;
        let found = Found::from(&file.metadata().map_err(wrong)?);
        Ok(Self {
            file: Mutex::new(file),
            found,
            version: Version {
                size: Some(found.size),
                mtime_ns: found.mtime_ns,
                etag: None,
            },
        })
    }
}

impl ByteSource for Disk {
    fn len(&self) -> Option<u64> {
        Some(self.found.size)
    }

    fn version(&self) -> &Version {
        &self.version
    }

    fn read_at(&self, offset: u64, buf: &mut [u8], cancel: &Cancel) -> Result<usize, VfsError> {
        if cancel.is_cancelled() {
            return Err(VfsErrorKind::Cancelled.into());
        }
        let mut file = self.file.lock().unwrap_or_else(PoisonError::into_inner);
        file.seek(SeekFrom::Start(offset))?;
        Ok(file.read(buf)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_from_a_server_stays_in_its_folder() {
        let folder = Side::Here("folder".into());
        for name in ["..", ".", "", "a/b", "a\0"] {
            let made = folder.child(name);
            // Windows gets another character in its place.
            assert!(made.is_err() || cfg!(windows), "{name:?}");
            if let Ok(made) = made {
                assert_eq!(made.parent().location(), folder.location());
            }
        }
        if cfg!(windows) {
            assert_eq!(allowed_here(r"..\..\a:b?.jpg"), ".._.._a_b_.jpg");
            assert_eq!(allowed_here("CON.jpg"), "_CON.jpg");
        }
    }

    #[test]
    fn a_folder_takes_its_files_along() {
        let at = |path: &str| Location {
            place: PlaceId(4),
            path: VPath::remote(path),
            member: None,
        };
        let items = [at("/a/b"), at("/a"), at("/ab"), at("/a")];
        assert_eq!(outermost(&items), [&items[1], &items[2]]);
    }
}
