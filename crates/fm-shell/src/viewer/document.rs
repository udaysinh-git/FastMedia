//! Files with more than one page: comic archives and PDF. The engine makes one picture per page.
//! Here is which one, and the pages that other files of this window were left at.

use std::collections::HashMap;

use fm_core::{ItemId, Location};
use fm_engine::ItemView;
use fm_ui::t;

use super::moves::To;

#[derive(Debug, Default)]
pub(crate) struct Pages {
    item: Option<ItemId>,
    location: Option<Location>,
    /// Counted from 0.
    page: u32,
    /// 0 until the file has told.
    count: u32,
    left_at: HashMap<Location, u32>,
}

impl Pages {
    /// The item in focus is this one. `view` is what the engine knows about it.
    pub fn follow(
        &mut self,
        item: ItemId,
        view: &ItemView,
        location: impl FnOnce() -> Option<Location>,
    ) {
        if self.item != Some(item) {
            self.item = Some(item);
            self.location = location();
            let left_at = self.location.as_ref().and_then(|at| self.left_at.get(at));
            self.page = left_at.copied().unwrap_or(0);
            self.count = 0;
        }
        match view.pages {
            Some(count) => self.count = count,
            // The file has fewer pages than it had.
            None if view.error.is_some() && self.count == 0 && self.page > 0 => self.set(0),
            None => {}
        }
    }

    /// The page of an item to show.
    pub fn page_of(&self, item: ItemId) -> u32 {
        if self.item == Some(item) {
            self.page
        } else {
            0
        }
    }

    /// Returns false when there is no such page, so that the next file may follow.
    pub fn turn(&mut self, item: ItemId, to: To) -> bool {
        if self.item != Some(item) {
            return false;
        }
        let last = self.count.saturating_sub(1);
        let page = match to {
            To::Next => self.page.saturating_add(1),
            To::Previous if self.page == 0 => return false,
            To::Previous => self.page - 1,
            To::First => 0,
            To::Last => last,
        };
        if page == self.page || page > last {
            return false;
        }
        self.set(page);
        true
    }

    /// How many pages the item has, 0 while nobody knows.
    pub fn count(&self, item: ItemId) -> u32 {
        if self.item == Some(item) {
            self.count
        } else {
            0
        }
    }

    /// Goes to a page, counted from 0. Returns false when it is the present one or there is none.
    pub fn go_to(&mut self, item: ItemId, page: u32) -> bool {
        if page >= self.count(item) || page == self.page {
            return false;
        }
        self.set(page);
        true
    }

    fn set(&mut self, page: u32) {
        self.page = page;
        if let Some(location) = &self.location {
            self.left_at.insert(location.clone(), page);
        }
    }

    /// `Page 3 of 12`, for a file that has several.
    pub fn text(&self, item: ItemId) -> Option<String> {
        (self.item == Some(item) && self.count > 1).then(|| {
            t!(
                "view-page",
                page = (self.page + 1).to_string(),
                total = self.count.to_string()
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use fm_core::{PlaceId, SetId, VPath};

    use super::*;

    fn item(slot: u32) -> ItemId {
        let set = SetId(1);
        ItemId { set, slot }
    }

    fn show(pages: &mut Pages, slot: u32, count: u32) {
        let view = ItemView {
            pages: Some(count),
            ..ItemView::default()
        };
        let location = Location {
            place: PlaceId::LOCAL,
            path: VPath::local(slot.to_string()),
            member: None,
        };
        pages.follow(item(slot), &view, || Some(location));
    }

    #[test]
    fn pages_turn_until_the_file_ends() {
        let mut pages = Pages::default();
        show(&mut pages, 1, 3);
        assert_eq!(pages.text(item(1)).as_deref(), Some("Page 1 of 3"));
        assert!(!pages.turn(item(1), To::Previous));
        assert!(!pages.turn(item(1), To::First));
        assert!(pages.turn(item(1), To::Next));
        assert!(pages.turn(item(1), To::Last));
        assert_eq!(pages.page_of(item(1)), 2);
        assert!(!pages.turn(item(1), To::Next));
        assert!(!pages.turn(item(1), To::Last));
        assert!(pages.turn(item(1), To::Previous));
        // A picture has one page, and the comic is open where it was left.
        show(&mut pages, 2, 1);
        assert!(!pages.turn(item(2), To::Next));
        assert_eq!((pages.page_of(item(2)), pages.text(item(2))), (0, None));
        show(&mut pages, 1, 3);
        assert_eq!(pages.page_of(item(1)), 1);
    }
}
