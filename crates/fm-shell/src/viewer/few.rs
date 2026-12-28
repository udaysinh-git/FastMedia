//! The files that were chosen in the grid and opened together. The viewer goes through them as if
//! the folder had no others, while the folder itself stays open and keeps its selection.

use std::cell::RefCell;
use std::ops::Range;
use std::sync::Arc;

use fm_core::{Direction, GridSource as _, ItemId, SetId, SetSnapshot};
use fm_engine::Engine;

use crate::state::WindowState;

/// The filmstrip asks for the thumbnails of at most so many files of the folder.
const THUMBS: usize = 400;

#[derive(Debug, Default)]
pub(crate) struct Few {
    set: Option<SetId>,
    slots: Vec<u32>,
    /// Counts the choices, so that nobody takes one for another.
    round: u64,
    /// The folder without the others, and the revision of the folder that it was made from.
    made: RefCell<Option<(u64, Arc<SetSnapshot>)>>,
}

/// What the viewer goes through: the chosen files, or else everything in the set of the window.
pub(crate) fn set(window: &WindowState, engine: &Engine) -> Option<Arc<SetSnapshot>> {
    let set = engine.snapshot(window.set?)?;
    Some(window.viewer.few.of(set))
}

impl Few {
    pub fn choose(&mut self, items: &[ItemId]) {
        self.set = items.first().map(|item| item.set);
        self.slots = items.iter().map(|item| item.slot).collect();
        self.round += 1;
        self.made = RefCell::default();
    }

    /// The viewer shows the whole folder again. Returns what was chosen.
    pub fn take(&mut self) -> Vec<ItemId> {
        self.made = RefCell::default();
        let slots = std::mem::take(&mut self.slots).into_iter();
        let set = self.set.take();
        set.map_or_else(Vec::new, |set| {
            slots.map(|slot| ItemId { set, slot }).collect()
        })
    }

    pub fn is_on(&self, set: SetId) -> bool {
        self.set == Some(set)
    }

    /// Takes in an item that got the focus in another way, such as a file that is back from the
    /// trash.
    pub fn follow(&mut self, focus: ItemId, folder: &SetSnapshot) {
        let is_new = self.is_on(focus.set) && !self.slots.contains(&focus.slot);
        if is_new && folder.index_of(focus).is_some() {
            self.slots.push(focus.slot);
            self.round += 1;
            self.made = RefCell::default();
        }
    }

    pub fn of(&self, folder: Arc<SetSnapshot>) -> Arc<SetSnapshot> {
        if !self.is_on(folder.id) {
            return folder;
        }
        let mut made = self.made.borrow_mut();
        if let Some((rev, set)) = &*made
            && *rev == folder.rev
        {
            return Arc::clone(set);
        }
        let place = |slot: &u32| {
            let rank = folder.rank.get(*slot as usize)?;
            (*rank != u32::MAX).then_some((*rank, *slot))
        };
        let mut found: Vec<_> = self.slots.iter().filter_map(place).collect();
        found.sort_unstable();
        let mut rank = vec![u32::MAX; folder.rank.len()];
        for (index, (_, slot)) in (0u32..).zip(&found) {
            rank[*slot as usize] = index;
        }
        let set = Arc::new(SetSnapshot {
            // Another number than that of the folder, for those who remember what they have seen.
            rev: folder.rev + (self.round << 40),
            order: found.iter().map(|(_, slot)| *slot).collect(),
            rank: rank.into(),
            ..(*folder).clone()
        });
        *made = Some((folder.rev, Arc::clone(&set)));
        set
    }

    /// The one that comes next, so that the engine can read it ahead. The engine only knows the
    /// order of the folder.
    pub fn after(&self, item: ItemId, direction: Direction) -> Option<ItemId> {
        let made = self.made.borrow();
        let (_, set) = made.as_ref()?;
        let at = set.index_of(item)?;
        set.item_at(match direction {
            Direction::Backward => at.checked_sub(1)?,
            Direction::Forward => at + 1,
        })
    }
}

/// The part of the folder in which these places of the chosen files lie, near `focus`.
pub(super) fn in_folder(
    set: &SetSnapshot,
    folder: &SetSnapshot,
    places: Range<usize>,
    focus: Option<ItemId>,
) -> Range<usize> {
    let places = places.filter_map(|at| folder.index_of(set.item_at(at)?));
    let (first, last) = places.fold((usize::MAX, 0), |(first, last), at| {
        (first.min(at), last.max(at))
    });
    if first > last {
        return 0..0;
    }
    if last - first < THUMBS {
        return first..last + 1;
    }
    let middle = focus.and_then(|item| folder.index_of(item));
    let begin = middle.unwrap_or(first).saturating_sub(THUMBS / 2);
    let begin = begin.clamp(first, last + 1 - THUMBS);
    begin..begin + THUMBS
}

#[cfg(test)]
mod tests {
    use fm_core::{ItemDetails, ListState, Location, Row, StoreView, Version};

    use super::*;

    struct Nothing;

    impl StoreView for Nothing {
        fn row(&self, _: u32) -> Option<Row<'_>> {
            None
        }

        fn location(&self, _: u32) -> Option<Location> {
            None
        }

        fn version(&self, _: u32) -> Option<Version> {
            None
        }

        fn details(&self, _: u32) -> Option<Arc<ItemDetails>> {
            None
        }
    }

    fn folder(rev: u64, order: &[u32]) -> Arc<SetSnapshot> {
        let mut rank = vec![u32::MAX; 8];
        for (index, slot) in (0u32..).zip(order) {
            rank[*slot as usize] = index;
        }
        Arc::new(SetSnapshot {
            id: SetId(1),
            rev,
            state: ListState::Complete,
            store: Arc::new(Nothing),
            order: order.into(),
            rank: rank.into(),
        })
    }

    fn item(slot: u32) -> ItemId {
        ItemId {
            set: SetId(1),
            slot,
        }
    }

    #[test]
    fn only_the_chosen_files_count_in_the_order_of_the_folder() {
        let mut few = Few::default();
        let all = folder(1, &[7, 6, 5, 4, 3, 2, 1, 0]);
        assert_eq!(few.of(Arc::clone(&all)).len(), 8);
        few.choose(&[item(1), item(3), item(6)]);
        let set = few.of(Arc::clone(&all));
        assert_eq!(*set.order, [6, 3, 1]);
        assert_eq!(
            (set.index_of(item(3)), set.index_of(item(4))),
            (Some(1), None)
        );
        assert_eq!(few.after(item(3), Direction::Forward), Some(item(1)));
        assert_eq!(few.after(item(6), Direction::Backward), None);
        assert_eq!(in_folder(&set, &all, 0..2, None), 1..5);

        // One is deleted and comes back in another place of the list.
        assert_eq!(*few.of(folder(2, &[7, 6, 5, 4, 2, 1, 0])).order, [6, 1]);
        let back = folder(3, &[7, 6, 5, 4, 2, 1, 0]);
        few.follow(item(5), &back);
        assert_eq!(*few.of(back).order, [6, 5, 1]);
        assert_eq!(few.take(), [item(1), item(3), item(6), item(5)]);
        assert_eq!(few.of(all).len(), 8);
    }
}
