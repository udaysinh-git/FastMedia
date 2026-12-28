//! The entries of a set by slot.

use std::collections::HashMap;
use std::sync::Arc;

use fm_core::{
    EntryFlags, ItemDetails, Location, MediaKind, PlaceId, Row, StoreView, VPath, Version,
    VfsError, VfsErrorKind,
};

use crate::natural::Keys;
use crate::storage::{Name, Stat, is_plain, join, join_text, split};

const NO_SIZE: u64 = u64::MAX;
const NO_DATE: i64 = i64::MIN;

/// Never changes once a snapshot holds it.
#[derive(Clone, Default)]
pub(crate) struct EntryStore {
    place: PlaceId,
    folders: Vec<VPath>,
    /// All names for display, one after the other.
    text: String,
    slots: Vec<Slot>,
    /// Files whose place cannot be put together from folder and display name.
    exact: HashMap<u32, Location>,
    details: HashMap<u32, Arc<ItemDetails>>,
}

#[derive(Clone, Copy)]
struct Slot {
    size: u64,
    mtime_ns: i64,
    name_at: u32,
    name_len: u32,
    folder: u32,
    kind: MediaKind,
    flags: EntryFlags,
}

impl Slot {
    fn stat(&self) -> Stat {
        Stat {
            kind: self.kind,
            size: (self.size != NO_SIZE).then_some(self.size),
            mtime_ns: (self.mtime_ns != NO_DATE).then_some(self.mtime_ns),
            flags: self.flags,
        }
    }

    fn set(&mut self, stat: Stat) {
        self.kind = stat.kind;
        self.size = stat.size.unwrap_or(NO_SIZE);
        self.mtime_ns = stat.mtime_ns.unwrap_or(NO_DATE);
        self.flags = stat.flags;
    }
}

impl StoreView for EntryStore {
    fn row(&self, slot: u32) -> Option<Row<'_>> {
        let slot = self.slots.get(slot as usize)?;
        let stat = slot.stat();
        let at = slot.name_at as usize;
        Some(Row {
            name: &self.text[at..at + slot.name_len as usize],
            kind: stat.kind,
            size: stat.size,
            mtime_ns: stat.mtime_ns,
            flags: stat.flags,
        })
    }

    fn location(&self, slot: u32) -> Option<Location> {
        if let Some(location) = self.exact.get(&slot) {
            return Some(location.clone());
        }
        let folder = self
            .folders
            .get(self.slots.get(slot as usize)?.folder as usize)?;
        Some(Location {
            place: self.place,
            path: join_text(folder, self.row(slot)?.name),
            member: None,
        })
    }

    fn version(&self, slot: u32) -> Option<Version> {
        let stat = self.slots.get(slot as usize)?.stat();
        stat.is_complete().then_some(Version {
            size: stat.size,
            mtime_ns: stat.mtime_ns,
            etag: None,
        })
    }

    fn details(&self, slot: u32) -> Option<Arc<ItemDetails>> {
        self.details.get(&slot).cloned()
    }
}

/// A store in the making. Its owner hands out clones of `store`, and the next change copies it
/// when somebody still holds one.
pub(crate) struct Builder {
    pub store: Arc<EntryStore>,
    pub keys: Keys,
    folders: HashMap<VPath, u32>,
}

impl Builder {
    pub fn new(place: PlaceId) -> Self {
        let store = EntryStore {
            place,
            ..EntryStore::default()
        };
        Self {
            store: Arc::new(store),
            keys: Keys::default(),
            folders: HashMap::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.keys.len()
    }

    fn edit(&mut self) -> &mut EntryStore {
        Arc::make_mut(&mut self.store)
    }

    pub fn folder(&mut self, path: &VPath) -> u32 {
        if let Some(id) = self.folders.get(path) {
            return *id;
        }
        let store = self.edit();
        let id = store.folders.len() as u32;
        store.folders.push(path.clone());
        self.folders.insert(path.clone(), id);
        id
    }

    /// The error `TooLarge` when 32 bits are not enough for all names.
    pub fn add(&mut self, folder: u32, name: &Name, stat: Stat) -> Result<u32, VfsError> {
        let slot = self.push(&name.display(), folder, stat)?;
        self.set_exact(slot, folder, name);
        Ok(slot)
    }

    /// Takes over an item of another store with the next slot. Gives its folder and name, unless
    /// it is in another place or inside an archive.
    pub fn adopt(
        &mut self,
        location: Option<&Location>,
        row: Option<Row<'_>>,
        details: Option<Arc<ItemDetails>>,
    ) -> Result<Option<(u32, Name)>, VfsError> {
        let place = self.store.place;
        let parts = location
            .filter(|location| is_plain(location, place))
            .and_then(split);
        let parts = parts.map(|(folder, name)| (self.folder(&folder), name));
        let row = row.unwrap_or(Row {
            name: "",
            kind: MediaKind::Other,
            size: None,
            mtime_ns: None,
            flags: EntryFlags::DELETED,
        });
        let stat = Stat {
            kind: row.kind,
            size: row.size,
            mtime_ns: row.mtime_ns,
            flags: row.flags,
        };
        let folder = parts.as_ref().map_or(0, |(folder, _)| *folder);
        let slot = self.push(row.name, folder, stat)?;
        if let Some(location) = location
            && !matches!(&parts, Some((_, Name::Text(name))) if name == row.name)
        {
            self.edit().exact.insert(slot, location.clone());
        }
        if let Some(details) = details {
            self.edit().details.insert(slot, details);
        }
        Ok(parts)
    }

    fn push(&mut self, name: &str, folder: u32, stat: Stat) -> Result<u32, VfsError> {
        // `u32::MAX` means "not shown" in a rank.
        let slot = u32::try_from(self.len()).ok().filter(|n| *n < u32::MAX);
        let slot = slot.ok_or(VfsErrorKind::TooLarge)?;
        let store = self.edit();
        let mut new = Slot {
            size: NO_SIZE,
            mtime_ns: NO_DATE,
            name_at: 0,
            name_len: 0,
            folder,
            kind: stat.kind,
            flags: stat.flags,
        };
        new.set(stat);
        (new.name_at, new.name_len) = store.push_text(name)?;
        store.slots.push(new);
        self.keys.push(name);
        Ok(slot)
    }

    /// Another name for the same file.
    pub fn respell(&mut self, slot: u32, folder: u32, name: &Name) -> Result<(), VfsError> {
        let store = self.edit();
        let (at, len) = store.push_text(&name.display())?;
        let entry = &mut store.slots[slot as usize];
        (entry.name_at, entry.name_len) = (at, len);
        entry.folder = folder;
        store.exact.remove(&slot);
        self.keys.set(slot, &name.display());
        self.set_exact(slot, folder, name);
        Ok(())
    }

    fn set_exact(&mut self, slot: u32, folder: u32, name: &Name) {
        if !matches!(name, Name::Text(_)) {
            let store = self.edit();
            let location = Location {
                place: store.place,
                path: join(&store.folders[folder as usize], name),
                member: None,
            };
            store.exact.insert(slot, location);
        }
    }

    /// True when something is different now.
    pub fn update(&mut self, slot: u32, mut stat: Stat) -> bool {
        let old = self.store.slots[slot as usize].stat();
        if !stat.is_complete() {
            stat = Stat {
                kind: stat.kind,
                ..old
            };
        }
        stat.flags |= old.flags & EntryFlags::OPENED;
        // A server gives names only, and a film `a.ts` that somebody has opened stays one.
        if self.store.place != PlaceId::LOCAL
            && old.flags.contains(EntryFlags::OPENED)
            && stat.kind == MediaKind::Other
        {
            stat.kind = old.kind;
        }
        if stat == old {
            return false;
        }
        self.edit().slots[slot as usize].set(stat);
        true
    }

    pub fn stat(&self, slot: u32) -> Stat {
        self.store.slots[slot as usize].stat()
    }

    pub fn set(&mut self, slot: u32, stat: Stat) {
        self.edit().slots[slot as usize].set(stat);
    }

    pub fn delete(&mut self, slot: u32) {
        self.edit().slots[slot as usize].flags |= EntryFlags::DELETED;
    }

    pub fn flags(&self, slot: u32) -> EntryFlags {
        self.store.slots[slot as usize].flags
    }
}

impl EntryStore {
    fn push_text(&mut self, name: &str) -> Result<(u32, u32), VfsError> {
        let at = self.text.len();
        if u32::try_from(at + name.len()).is_err() {
            return Err(VfsErrorKind::TooLarge.into());
        }
        self.text.push_str(name);
        Ok((at as u32, name.len() as u32))
    }
}
