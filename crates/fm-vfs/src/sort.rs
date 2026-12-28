//! Display order: which slots are shown, and where.

use std::cmp::Ordering;
use std::sync::Arc;

use fm_core::{EntryFlags, MediaKind, Row, Sort, SortKey, StoreView};
use rayon::slice::ParallelSliceMut;

use crate::FolderView;
use crate::natural::{Keys, fold};
use crate::store::OPENED;

/// Below this other threads cost more than they save.
const PARALLEL: usize = 20_000;

/// `SetSnapshot::order` and `SetSnapshot::rank`.
#[derive(Clone, Default, PartialEq)]
pub(crate) struct Order {
    pub order: Arc<[u32]>,
    pub rank: Arc<[u32]>,
}

/// Kinds of files that are shown. Folders always are. Empty shows every kind.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Kinds(u16);

impl Kinds {
    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub fn contains(self, kind: MediaKind) -> bool {
        self.0 & Self::bit(kind) != 0
    }

    #[must_use]
    pub fn with(self, kind: MediaKind) -> Self {
        Self(self.0 | Self::bit(kind))
    }

    #[must_use]
    pub fn without(self, kind: MediaKind) -> Self {
        Self(self.0 & !Self::bit(kind))
    }

    fn bit(kind: MediaKind) -> u16 {
        1 << kind as u16
    }
}

struct Item {
    slot: u32,
    not_a_folder: bool,
    /// `None` sorts last in both directions.
    value: Option<u64>,
}

/// `keys` has the names of all slots of `store`.
pub(crate) fn order(store: &dyn StoreView, keys: &Keys, view: &FolderView) -> Order {
    let sort = view.sort;
    let filter = fold(&view.filter);
    let slots = keys.len() as u32;
    let mut items = Vec::with_capacity(keys.len());
    let mut only_opened = true;
    for slot in 0..slots {
        let Some(row) = store.row(slot) else {
            continue;
        };
        if row.flags.contains(EntryFlags::DELETED) {
            continue;
        }
        let opened = row.flags.contains(OPENED);
        only_opened &= opened;
        let hidden = !view.hidden && row.flags.contains(EntryFlags::HIDDEN);
        if !opened && (hidden || view.media_only && !has_viewer(row.kind)) {
            continue;
        }
        let is_file = row.kind != MediaKind::Folder;
        if is_file && !view.kinds.is_empty() && !view.kinds.contains(row.kind) {
            continue;
        }
        if !filter.is_empty() && !has(row.name, &filter) {
            continue;
        }
        items.push(Item {
            slot,
            not_a_folder: sort.folders_first && is_file,
            value: value(store, slot, &row, sort.key),
        });
    }
    // Files opened together stay as they were given until the user picks an order.
    if !(only_opened && sort == Sort::default()) {
        let by = |a: &Item, b: &Item| compare(store, keys, sort, a, b);
        if items.len() < PARALLEL {
            items.sort_unstable_by(by);
        } else {
            items.par_sort_unstable_by(by);
        }
    }
    let mut rank = vec![u32::MAX; keys.len()];
    for (at, item) in items.iter().enumerate() {
        rank[item.slot as usize] = at as u32;
    }
    Order {
        order: items.iter().map(|item| item.slot).collect(),
        rank: rank.into(),
    }
}

/// Whether a part of `name` is `filter`, which is in lower case. Runs for every name after each
/// typed letter, so it copies only names that are not ASCII.
fn has(name: &str, filter: &str) -> bool {
    if !name.is_ascii() {
        return fold(name).contains(filter);
    }
    let mut parts = name.as_bytes().windows(filter.len());
    parts.any(|part| part.eq_ignore_ascii_case(filter.as_bytes()))
}

fn has_viewer(kind: MediaKind) -> bool {
    use MediaKind as Kind;
    matches!(
        kind,
        Kind::Image | Kind::Video | Kind::Audio | Kind::Model | Kind::Splat
    )
}

/// Never equal for two slots, so the result does not depend on the order of the input.
fn compare(store: &dyn StoreView, keys: &Keys, sort: Sort, a: &Item, b: &Item) -> Ordering {
    let turned = |order: Ordering, turn: bool| if turn { order.reverse() } else { order };
    let by_value = || match (a.value, b.value) {
        (Some(a), Some(b)) => turned(a.cmp(&b), sort.descending),
        (a, b) => a.is_none().cmp(&b.is_none()),
    };
    let by_name = || {
        let name = |slot| store.row(slot).map(|row| row.name);
        // Equal names are in different folders.
        let path = |slot| store.location(slot).map(|location| location.path);
        let bytes = |slot| path(slot).map(|path| path.as_bytes().to_vec());
        let order = keys
            .get(a.slot)
            .cmp(keys.get(b.slot))
            .then_with(|| name(a.slot).cmp(&name(b.slot)))
            .then_with(|| bytes(a.slot).cmp(&bytes(b.slot)));
        turned(order, sort.descending && sort.key == SortKey::Name)
    };
    a.not_a_folder
        .cmp(&b.not_a_folder)
        .then_with(by_value)
        .then_with(by_name)
        .then(a.slot.cmp(&b.slot))
}

/// The sort key as a number. `None` for unknown values and for the order by name.
fn value(store: &dyn StoreView, slot: u32, row: &Row<'_>, key: SortKey) -> Option<u64> {
    let signed = |value: i64| (value as u64) ^ (1 << 63);
    let details = || store.details(slot);
    match key {
        SortKey::Name => None,
        SortKey::Modified => row.mtime_ns.map(signed),
        SortKey::Size => row.size,
        SortKey::Kind => Some(kind_value(row)),
        SortKey::Dimensions => Some(details()?.dimensions?.pixels()),
        SortKey::Taken => details()?.taken_ns.map(signed),
        SortKey::Rating => details()?.rating.map(u64::from),
    }
}

/// The kind in the first byte, then the start of the extension.
fn kind_value(row: &Row<'_>) -> u64 {
    let mut bytes = [0; 8];
    bytes[0] = match row.kind {
        MediaKind::Folder => 0,
        MediaKind::Image => 1,
        MediaKind::Video => 2,
        MediaKind::Audio => 3,
        MediaKind::Model => 4,
        MediaKind::Splat => 5,
        MediaKind::Archive => 6,
        MediaKind::Document => 7,
        MediaKind::Other => 8,
    };
    if row.kind != MediaKind::Folder
        && let Some((_, extension)) = row.name.rsplit_once('.')
    {
        for (to, from) in bytes[1..].iter_mut().zip(extension.bytes()) {
            *to = from.to_ascii_lowercase();
        }
    }
    u64::from_be_bytes(bytes)
}
