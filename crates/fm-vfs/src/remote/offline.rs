//! Folders of servers that the user wants to have on this computer. Nothing makes room for others
//! here: they stay until he does not want them any more.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use fm_core::{Location, PlaceId, SourceKey, VPath, Version};

use super::originals::private_folder;
use super::{listings, lock};
use crate::storage::Entry;

/// In each folder, with the path that it has on the server.
const PATH: &str = "path";
const LISTING: &str = "list";
const PART: &str = "part";

/// One folder on the disk for each folder of a server, in a folder for each place.
pub struct Offline {
    folder: PathBuf,
    /// Read once for each place.
    known: Mutex<HashMap<PlaceId, Arc<[Kept]>>>,
}

struct Kept {
    path: VPath,
    dir: PathBuf,
    /// Files that are there as a whole.
    files: HashSet<String>,
}

impl Kept {
    fn has(&self, path: &VPath) -> bool {
        let (path, folder) = (path.as_bytes(), self.path.as_bytes());
        let folder = folder.strip_suffix(b"/").unwrap_or(folder);
        path.strip_prefix(folder)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(b"/"))
    }
}

pub(super) fn name_of(key: &SourceKey) -> String {
    key.0.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn key(place: PlaceId, folder: &VPath) -> SourceKey {
    let path = folder.as_bytes();
    let location = Location {
        place,
        path: VPath::remote(path.strip_suffix(b"/").unwrap_or(path)),
        member: None,
    };
    SourceKey::new(&place.0.to_le_bytes(), &location, &Version::default())
}

fn files(folder: &Path) -> impl Iterator<Item = fs::DirEntry> + use<> {
    fs::read_dir(folder).into_iter().flatten().flatten()
}

impl Offline {
    /// Touches the disk only with the first place.
    pub fn new(folder: impl Into<PathBuf>) -> Self {
        Self {
            folder: folder.into(),
            known: Mutex::default(),
        }
    }

    fn of(&self, place: PlaceId) -> PathBuf {
        self.folder.join(format!("{:08x}", place.0))
    }

    /// Where a folder has its files.
    pub(super) fn dir(&self, place: PlaceId, folder: &VPath) -> PathBuf {
        self.of(place).join(name_of(&key(place, folder)))
    }

    fn known(&self, place: PlaceId) -> Arc<[Kept]> {
        let mut known = lock(&self.known);
        let known = known.entry(place).or_insert_with(|| {
            let folders = files(&self.of(place)).filter_map(|entry| {
                let dir = entry.path();
                let path = fs::read(dir.join(PATH)).ok()?;
                let files = files(&dir).filter_map(|file| file.file_name().into_string().ok());
                Some(Kept {
                    path: VPath::remote(path),
                    files: files.filter(|name| !name.contains('.')).collect(),
                    dir,
                })
            });
            folders.collect()
        });
        Arc::clone(known)
    }

    /// Something on the disk is different.
    fn changed(&self, place: PlaceId) {
        lock(&self.known).remove(&place);
    }

    /// Reads the disk, so that later questions do not.
    pub(super) fn look(&self, place: PlaceId) {
        self.known(place);
    }

    /// The folders of a place, by name.
    pub fn folders(&self, place: PlaceId) -> Vec<VPath> {
        let mut folders: Vec<_> = self.known(place).iter().map(|k| k.path.clone()).collect();
        folders.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
        folders
    }

    /// Whether this folder or one above it is kept.
    pub fn has(&self, place: PlaceId, path: &VPath) -> bool {
        self.known(place).iter().any(|kept| kept.has(path))
    }

    /// The file on the disk, when it is there.
    pub(super) fn file(&self, place: PlaceId, path: &VPath, key: &SourceKey) -> Option<PathBuf> {
        let known = self.known(place);
        let mut kept = known.iter().filter(|kept| kept.has(path)).peekable();
        kept.peek()?;
        let name = name_of(key);
        let kept = kept.find(|kept| kept.files.contains(&name))?;
        Some(kept.dir.join(name))
    }

    pub(super) fn listing(
        &self,
        place: PlaceId,
        folder: &VPath,
    ) -> Option<(Vec<Entry>, SystemTime)> {
        let known = self.known(place);
        let name = name_of(&key(place, folder));
        let mut kept = known.iter().filter(|kept| kept.has(folder));
        kept.find_map(|kept| {
            let bytes = fs::read(kept.dir.join(&name).with_extension(LISTING)).ok()?;
            listings::read(&bytes, folder)
        })
    }

    /// Makes room for a folder and what is in it.
    pub(super) fn begin(&self, place: PlaceId, folder: &VPath) -> io::Result<()> {
        let dir = self.dir(place, folder);
        private_folder(&dir)?;
        fs::write(dir.join(PATH), folder.as_bytes())?;
        self.changed(place);
        Ok(())
    }

    /// `root` is the folder of [`Self::begin`], and `folder` that one or one below it.
    pub(super) fn put_listing(
        &self,
        place: PlaceId,
        root: &VPath,
        folder: &VPath,
        entries: &[Entry],
    ) -> io::Result<PathBuf> {
        let path = self
            .dir(place, root)
            .join(name_of(&key(place, folder)))
            .with_extension(LISTING);
        let part = path.with_extension(PART);
        fs::write(&part, listings::write(folder, entries, SystemTime::now()))?;
        fs::rename(&part, &path)?;
        Ok(path)
    }

    /// Removes what is not in the folder of the server any more. `now` has all that is.
    pub(super) fn end(&self, place: PlaceId, root: &VPath, now: &HashSet<PathBuf>) {
        for file in files(&self.dir(place, root)) {
            let path = file.path();
            if !now.contains(&path)
                && file.file_name() != PATH
                && let Err(error) = fs::remove_file(&path)
            {
                tracing::debug!(%error, "an old file of a kept folder stays");
            }
        }
        self.changed(place);
    }

    /// Some of it is there.
    pub(super) fn pause(&self, place: PlaceId) {
        self.changed(place);
    }

    /// Removes a folder that nobody wants to have here any more.
    pub fn remove(&self, place: PlaceId, folder: &VPath) -> io::Result<()> {
        let removed = gone(fs::remove_dir_all(self.dir(place, folder)));
        self.changed(place);
        removed
    }

    /// Removes all folders of a place.
    pub fn forget(&self, place: PlaceId) -> io::Result<()> {
        let removed = gone(fs::remove_dir_all(self.of(place)));
        self.changed(place);
        removed
    }

    /// Bytes on the disk. Reads it.
    pub fn size_of(&self, place: PlaceId) -> u64 {
        let folders = files(&self.of(place)).flat_map(|folder| files(&folder.path()));
        let sizes = folders.filter_map(|file| Some(fs::metadata(file.path()).ok()?.len()));
        sizes.sum()
    }
}

fn gone(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        result => result,
    }
}
