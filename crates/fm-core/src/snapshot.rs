//! The contents of an open folder as the interface reads them.

use std::fmt;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use crate::{ItemId, Location, MediaKind, SetId, Size, Version, VfsError};

/// An immutable state of an open set. `fm-vfs` builds it on the listing thread, the engine hands
/// it out as an `Arc`, and any thread may read it. A change gives a new snapshot with a higher
/// `rev`, so a view never sees half of a change.
#[derive(Clone)]
pub struct SetSnapshot {
    pub id: SetId,
    pub rev: u64,
    pub state: ListState,
    pub store: Arc<dyn StoreView>,
    /// Slots in display order, after filter and sort.
    pub order: Arc<[u32]>,
    /// Slot to position in `order`, `u32::MAX` for items that are filtered out or deleted.
    pub rank: Arc<[u32]>,
}

impl fmt::Debug for SetSnapshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SetSnapshot")
            .field("id", &self.id)
            .field("rev", &self.rev)
            .field("state", &self.state)
            .field("len", &self.order.len())
            .finish_non_exhaustive()
    }
}

impl GridSource for SetSnapshot {
    fn rev(&self) -> u64 {
        self.rev
    }

    fn len(&self) -> usize {
        self.order.len()
    }

    fn item_at(&self, index: usize) -> Option<ItemId> {
        let slot = *self.order.get(index)?;
        Some(ItemId { set: self.id, slot })
    }

    fn index_of(&self, item: ItemId) -> Option<usize> {
        let rank = *self.rank.get(item.slot as usize)?;
        (item.set == self.id && rank != u32::MAX).then_some(rank as usize)
    }

    fn row(&self, item: ItemId) -> Option<Row<'_>> {
        (item.set == self.id).then(|| self.store.row(item.slot))?
    }

    fn details(&self, item: ItemId) -> Option<Arc<ItemDetails>> {
        (item.set == self.id).then(|| self.store.details(item.slot))?
    }
}

/// How far a listing has come.
#[derive(Clone, Debug)]
pub enum ListState {
    /// More entries follow. The counter reads `37 / 412+`.
    Listing {
        found: u32,
    },
    Complete,
    /// The listing stopped early. The entries found so far can be used.
    Partial(Arc<VfsError>),
    /// From a cache, last compared with the folder at `checked`.
    Stale {
        checked: SystemTime,
    },
}

/// The entries of a set by slot. Implemented by the entry store of `fm-vfs` and by fakes in tests.
///
/// Every call is a memory read: no lock that a writer holds for long, no disk, no allocation in
/// `row`. A slot that does not exist gives `None`.
pub trait StoreView: Send + Sync {
    fn row(&self, slot: u32) -> Option<Row<'_>>;
    /// Where the file is, in its native name. The engine opens files with it.
    fn location(&self, slot: u32) -> Option<Location>;
    /// As seen by the listing. Without a size and date the engine asks the file system.
    fn version(&self, slot: u32) -> Option<Version>;
    /// Known only after something has read the file or the catalogue.
    fn details(&self, slot: u32) -> Option<Arc<ItemDetails>>;
}

/// What grid, list and filmstrip read. The interface calls it inside a frame, so the rules of
/// [`StoreView`] hold here too.
#[allow(clippy::len_without_is_empty)] // `len() == 0` is all the callers need
pub trait GridSource {
    fn rev(&self) -> u64;
    /// Items in display order.
    fn len(&self) -> usize;
    fn item_at(&self, index: usize) -> Option<ItemId>;
    /// `None` when the item is filtered out, deleted or of another set.
    fn index_of(&self, item: ItemId) -> Option<usize>;
    fn row(&self, item: ItemId) -> Option<Row<'_>>;
    fn details(&self, item: ItemId) -> Option<Arc<ItemDetails>>;
}

/// The columns that a listing knows.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Row<'a> {
    /// For display. Bytes that are not Unicode are replaced, so never build a path from it.
    pub name: &'a str,
    pub kind: MediaKind,
    /// `None` until the second pass of the listing on Linux and macOS, and for folders.
    pub size: Option<u64>,
    /// Nanoseconds since 1970 in UTC.
    pub mtime_ns: Option<i64>,
    pub flags: EntryFlags,
}

bitflags::bitflags! {
    #[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
    pub struct EntryFlags: u8 {
        const HIDDEN = 1 << 0;
        const SYSTEM = 1 << 1;
        const READ_ONLY = 1 << 2;
        const SYMLINK = 1 << 3;
        /// Reading it would download it, for example from OneDrive.
        const PLACEHOLDER = 1 << 4;
        /// The file is gone. Its slot stays taken.
        const DELETED = 1 << 5;
        /// Opened by name, so no rule hides it, also when no listing has it.
        const OPENED = 1 << 7;
    }
}

/// Facts that need a look into the file or the catalogue.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ItemDetails {
    /// After orientation.
    pub dimensions: Option<Size>,
    pub duration: Option<Duration>,
    /// 1 to 5.
    pub rating: Option<u8>,
    /// Local time of the camera as nanoseconds since 1970.
    pub taken_ns: Option<i64>,
}

/// Display order of a set. The default is natural order by name with folders first.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub struct Sort {
    pub key: SortKey,
    pub descending: bool,
    pub folders_first: bool,
}

impl Default for Sort {
    fn default() -> Self {
        Self {
            key: SortKey::Name,
            descending: false,
            folders_first: true,
        }
    }
}

/// An item whose value is not known yet sorts last. Equal values fall back to the name.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub enum SortKey {
    #[default]
    Name,
    Modified,
    Size,
    Kind,
    Dimensions,
    Taken,
    Rating,
}
