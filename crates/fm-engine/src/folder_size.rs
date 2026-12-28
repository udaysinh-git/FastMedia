//! How much is below a folder, on this computer or on a server.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

use fm_core::{Cancel, EntryFlags, Location, MediaKind, PlaceId, VPath, VfsError, VfsErrorKind};
use fm_vfs::{Entry, ListOpts, LocalStorage, Name, Storage as _, child};

use crate::remotes::Servers;

/// Folders that are read at the same time.
const READERS: usize = 4;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct FolderSize {
    pub folders: u64,
    pub files: u64,
    pub bytes: u64,
    /// Folders that could not be read, so the rest is too small.
    pub closed: u64,
}

#[derive(Default)]
struct Count {
    folders: AtomicU64,
    files: AtomicU64,
    bytes: AtomicU64,
    closed: AtomicU64,
    is_over: AtomicBool,
    error: Mutex<Option<VfsError>>,
}

/// Goes on until it is dropped or has seen everything.
pub struct Measure {
    count: Arc<Count>,
    cancel: Cancel,
}

impl Measure {
    /// `None` while it is still counting. The error is that of the folder itself.
    pub fn result(&self) -> Option<Result<FolderSize, VfsError>> {
        if !self.count.is_over.load(Ordering::Acquire) {
            return None;
        }
        let error = self.count.error.lock();
        let error = error.unwrap_or_else(PoisonError::into_inner).take();
        Some(error.map_or_else(|| Ok(self.so_far()), Err))
    }

    pub fn so_far(&self) -> FolderSize {
        let read = |number: &AtomicU64| number.load(Ordering::Relaxed);
        FolderSize {
            folders: read(&self.count.folders),
            files: read(&self.count.files),
            bytes: read(&self.count.bytes),
            closed: read(&self.count.closed),
        }
    }
}

impl Drop for Measure {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl Servers {
    /// Counts what is below a folder. `wake` is called from another thread at the end.
    pub fn measure(
        &self,
        folder: &Location,
        wake: impl FnOnce() + Send + 'static,
    ) -> std::io::Result<Measure> {
        let (count, cancel) = (Arc::<Count>::default(), Cancel::new());
        let measure = Measure {
            count: Arc::clone(&count),
            cancel: cancel.clone(),
        };
        let (servers, folder) = (self.clone(), folder.clone());
        thread::Builder::new()
            .name("folder size".into())
            .spawn(move || {
                if let Err(error) = servers.walk(&folder, &count, &cancel) {
                    let place = count.error.lock();
                    *place.unwrap_or_else(PoisonError::into_inner) = Some(error);
                }
                count.is_over.store(true, Ordering::Release);
                if !cancel.is_cancelled() {
                    wake();
                }
            })?;
        Ok(measure)
    }

    fn entries(
        &self,
        place: PlaceId,
        folder: &VPath,
        cancel: &Cancel,
    ) -> Result<Vec<Entry>, VfsError> {
        if place != PlaceId::LOCAL {
            let at = Location {
                place,
                path: folder.clone(),
                member: None,
            };
            let storage = self.0.storage_of(&at).ok_or(VfsErrorKind::Offline)?;
            return storage.look(folder, cancel);
        }
        let mut all = Vec::new();
        LocalStorage.list(folder, ListOpts { stats: true }, cancel, &mut |page| {
            all.extend(page.entries);
            Ok(())
        })?;
        Ok(all)
    }

    fn walk(&self, root: &Location, count: &Count, cancel: &Cancel) -> Result<(), VfsError> {
        let mut level = vec![root.path.clone()];
        let mut is_first = true;
        while !level.is_empty() {
            let (next, at) = (Mutex::new(Vec::new()), AtomicUsize::new(0));
            let failed = Mutex::new(None);
            let read = || {
                while let Some(folder) = level.get(at.fetch_add(1, Ordering::Relaxed)) {
                    if cancel.is_cancelled() {
                        return;
                    }
                    match self.entries(root.place, folder, cancel) {
                        Ok(entries) => {
                            let below = add(count, folder, entries);
                            let next = next.lock();
                            next.unwrap_or_else(PoisonError::into_inner).extend(below);
                        }
                        Err(error) => {
                            tracing::debug!(%error, "a folder is not counted");
                            count.closed.fetch_add(1, Ordering::Relaxed);
                            let failed = failed.lock();
                            *failed.unwrap_or_else(PoisonError::into_inner) = Some(error);
                        }
                    }
                }
            };
            thread::scope(|scope| {
                for _ in 1..READERS.min(level.len()) {
                    scope.spawn(read);
                }
                read();
            });
            if cancel.is_cancelled() {
                return Err(VfsErrorKind::Cancelled.into());
            }
            let failed = failed.into_inner().unwrap_or_else(PoisonError::into_inner);
            if let Some(error) = failed.filter(|_| std::mem::take(&mut is_first)) {
                return Err(error);
            }
            is_first = false;
            level = next.into_inner().unwrap_or_else(PoisonError::into_inner);
        }
        Ok(())
    }
}

/// Returns the folders in it.
fn add(count: &Count, folder: &VPath, entries: Vec<Entry>) -> Vec<VPath> {
    let mut below = Vec::new();
    let (mut folders, mut files, mut bytes) = (0, 0, 0);
    for Entry { name, stat } in entries {
        if stat.kind != MediaKind::Folder {
            files += 1;
            bytes += stat.size.unwrap_or_default();
            continue;
        }
        folders += 1;
        // A link can lead back up.
        if stat.flags.contains(EntryFlags::SYMLINK) {
            continue;
        }
        match (folder.as_local(), &name) {
            (Some(folder), Name::Native(name)) => below.push(VPath::local(folder.join(name))),
            (None, Name::Bytes(name)) => {
                let folder = folder.as_bytes();
                let folder = folder.strip_suffix(b"/").unwrap_or(folder);
                below.push(VPath::remote([folder, b"/", name].concat()));
            }
            _ => below.push(child(folder, &name.display())),
        }
    }
    count.folders.fetch_add(folders, Ordering::Relaxed);
    count.files.fetch_add(files, Ordering::Relaxed);
    count.bytes.fetch_add(bytes, Ordering::Relaxed);
    below
}
