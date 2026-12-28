//! A set without a disk, for tests.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use fm_core::{
    EntryFlags, ItemDetails, ListState, Location, MediaKind, PlaceId, Row, SetId, SetSnapshot,
    StoreView, VPath, Version,
};

/// Files in one folder. The slot is the position in the list.
#[derive(Clone, Default)]
pub struct Files {
    pub files: Vec<(Location, String)>,
    /// Milliseconds since 1970 by slot, 0 for all others.
    pub changed: HashMap<u32, i64>,
    /// Slots of files that are only in the cloud.
    pub in_cloud: HashSet<u32>,
}

impl Files {
    pub fn new(files: &[Location]) -> Self {
        let named = |file: &Location| {
            let path = file.path.to_string_lossy().into_owned();
            let name = path.rsplit(['/', '\\']).next().unwrap_or(&path).to_owned();
            (file.clone(), name)
        };
        Self {
            files: files.iter().map(named).collect(),
            changed: HashMap::new(),
            in_cloud: HashSet::new(),
        }
    }

    pub fn of(place: u32, names: &[String]) -> Self {
        let location = |name: &String| Location {
            place: PlaceId(place),
            path: VPath::local(format!("folder/{name}")),
            member: None,
        };
        Self::new(&names.iter().map(location).collect::<Vec<_>>())
    }

    /// All files in the order of their slots.
    pub fn snapshot(self, id: SetId, rev: u64, state: ListState) -> SetSnapshot {
        let slots: Arc<[u32]> = (0..self.files.len() as u32).collect();
        SetSnapshot {
            id,
            rev,
            state,
            store: Arc::new(self),
            order: Arc::clone(&slots),
            rank: slots,
        }
    }
}

impl StoreView for Files {
    fn row(&self, slot: u32) -> Option<Row<'_>> {
        let (_, name) = self.files.get(slot as usize)?;
        Some(Row {
            name,
            kind: MediaKind::from_name(name),
            size: Some(1000),
            mtime_ns: Some(self.changed.get(&slot).copied().unwrap_or_default()),
            flags: match self.in_cloud.contains(&slot) {
                true => EntryFlags::PLACEHOLDER,
                false => EntryFlags::empty(),
            },
        })
    }

    fn location(&self, slot: u32) -> Option<Location> {
        Some(self.files.get(slot as usize)?.0.clone())
    }

    fn version(&self, slot: u32) -> Option<Version> {
        Some(Version {
            size: Some(1000),
            mtime_ns: Some(self.changed.get(&slot).copied().unwrap_or_default()),
            etag: None,
        })
    }

    fn details(&self, _: u32) -> Option<Arc<ItemDetails>> {
        None
    }
}
