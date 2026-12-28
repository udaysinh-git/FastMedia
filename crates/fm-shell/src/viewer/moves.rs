//! From item to item: the next one, the ends of the folder, and a press that comes before the
//! folder is listed.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use fm_core::{Direction, GridSource as _, ItemId, ListState, MediaKind, Nav, SetId, SetSnapshot};
use fm_engine::Engine;

use super::few;
use crate::commands::Outcome;
use crate::redraw::Dirty;
use crate::state::{Mode, WindowState};

/// A second press at the end of the folder within this time goes on at the other end.
pub const WRAP_WITHIN: Duration = Duration::from_millis(1500);
/// How long a press waits for the listing of a folder that was opened just now.
const LISTING: Duration = Duration::from_secs(1);
/// Moves that count for the speed, and the longest pause between two of them.
const MOVES: usize = 4;
const PAUSE: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum To {
    Next,
    Previous,
    First,
    Last,
}

/// The end of the folder that a press has met.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum End {
    First,
    Last,
}

#[derive(Debug, Default)]
pub struct Moves {
    times: VecDeque<Instant>,
    direction: Direction,
    end: Option<(End, Instant)>,
    /// Presses that wait for the listing.
    waiting: Vec<To>,
    /// The set and the time when it came to this window.
    since: Option<(SetId, Instant)>,
    /// Where the item in focus was last, for the move away from a deleted one.
    last_index: usize,
}

impl Moves {
    /// The end that a press has met and that the interface still names.
    pub fn end(&self) -> Option<End> {
        self.end.map(|(end, _)| end)
    }

    /// Where the item in focus is, or was before it was deleted.
    pub fn last_index(&self) -> usize {
        self.last_index
    }

    /// For the demand. `held` is known by the window.
    pub fn nav(&self, held: bool) -> Nav {
        let speed = match (self.times.front(), self.times.back()) {
            (Some(first), Some(last)) if self.times.len() > 1 => {
                let seconds = (*last - *first).as_secs_f32();
                (self.times.len() - 1) as f32 / seconds.max(0.001)
            }
            _ => 0.0,
        };
        Nav {
            direction: self.direction,
            items_per_second: speed,
            held,
        }
    }

    fn moved(&mut self, to: To, now: Instant) {
        if self.times.back().is_some_and(|last| now - *last > PAUSE) {
            self.times.clear();
        }
        if self.times.len() == MOVES {
            self.times.pop_front();
        }
        self.times.push_back(now);
        self.direction = match to {
            To::Next | To::First => Direction::Forward,
            To::Previous | To::Last => Direction::Backward,
        };
        self.end = None;
    }
}

/// Moves the focus of the window. `is_repeat` says that a held key asks again: it stops at the end
/// of the folder and does not go round.
pub fn go(
    window: &mut WindowState,
    engine: &Engine,
    to: To,
    now: Instant,
    is_repeat: bool,
) -> Outcome {
    if window.mode == Mode::Browser {
        return Outcome::Ignored;
    }
    if turn_page(window, to, now) {
        return Outcome::Done;
    }
    go_on(window, engine, to, now, is_repeat)
}

/// The same without the pages of a document.
pub(crate) fn go_on(
    window: &mut WindowState,
    engine: &Engine,
    to: To,
    now: Instant,
    is_repeat: bool,
) -> Outcome {
    let set = few::set(window, engine);
    let Some(set) = set.filter(|set| !is_too_early(window, set, now)) else {
        if !is_repeat {
            window.viewer.moves.waiting.push(to);
        }
        return Outcome::Done;
    };
    step(window, &set, to, now, is_repeat)
}

/// Goes to another page of a comic or a document. Returns false when it has no such page.
pub fn turn_page(window: &mut WindowState, to: To, now: Instant) -> bool {
    let Some(item) = window.focus.filter(|_| window.mode != Mode::Browser) else {
        return false;
    };
    let is_turned = window.viewer.turn_page(item, to, now);
    if is_turned {
        window.viewer.moves.end = None;
        window.dirty |= Dirty::CHROME | Dirty::MEDIA;
    }
    is_turned
}

/// Goes to the item at this position of the set, for instance after a click on it.
pub fn go_to(window: &mut WindowState, engine: &Engine, index: usize, now: Instant) -> Outcome {
    let set = few::set(window, engine);
    let item = set.and_then(|set| find(&set, std::iter::once(index)));
    let Some(item) = item.filter(|_| window.mode != Mode::Browser) else {
        return Outcome::Ignored;
    };
    window.viewer.moves.end = None;
    if window.focus != Some(item) {
        window.focus = Some(item);
        window.viewer.name_shown(now);
        window.dirty |= Dirty::CHROME | Dirty::MEDIA;
    }
    Outcome::Done
}

fn is_too_early(window: &WindowState, set: &SetSnapshot, now: Instant) -> bool {
    let since = window.viewer.moves.since;
    matches!(set.state, ListState::Listing { .. })
        && since.is_none_or(|(known, at)| known != set.id || now < at + LISTING)
}

fn step(
    window: &mut WindowState,
    set: &SetSnapshot,
    to: To,
    now: Instant,
    is_repeat: bool,
) -> Outcome {
    let len = set.len();
    let at = window.focus.and_then(|item| set.index_of(item));
    let moves = &mut window.viewer.moves;
    // The item after a deleted one has taken its place.
    let last = moves.last_index;
    let after = at.map_or(last, |at| at + 1);
    let before = at.unwrap_or(last).min(len);
    let mut found = match to {
        To::Next => find(set, after..len),
        To::Previous => find(set, (0..before).rev()),
        To::First => find(set, 0..len),
        To::Last => find(set, (0..len).rev()),
    };
    if found.is_none() {
        let end = match to {
            To::Next | To::Last => End::Last,
            To::Previous | To::First => End::First,
        };
        let again = moves
            .end
            .is_some_and(|(known, at)| known == end && now < at + WRAP_WITHIN);
        if again && !is_repeat && window.viewer.options.wrap {
            found = match end {
                End::Last => find(set, 0..len),
                End::First => find(set, (0..len).rev()),
            };
        } else {
            moves.end = Some((end, now));
            window.dirty |= Dirty::CHROME;
            return if is_repeat {
                Outcome::Ignored
            } else {
                Outcome::Done
            };
        }
    }
    let Some(item) = found else {
        return Outcome::Ignored;
    };
    window.viewer.moves.moved(to, now);
    if window.focus != Some(item) {
        window.focus = Some(item);
        window.viewer.name_shown(now);
        window.dirty |= Dirty::CHROME | Dirty::MEDIA;
    }
    Outcome::Done
}

fn find(set: &SetSnapshot, indices: impl Iterator<Item = usize>) -> Option<ItemId> {
    let mut items = indices.filter_map(|index| set.item_at(index));
    items.find(|item| {
        set.row(*item)
            .is_some_and(|row| row.kind != MediaKind::Folder)
    })
}

/// What changes with the time and with the listing. Returns when it wants to be called again.
pub fn update(window: &mut WindowState, engine: &Engine, now: Instant) -> Option<Instant> {
    let moves = &mut window.viewer.moves;
    let mut next = None;
    if let Some((_, at)) = moves.end {
        let until = at + WRAP_WITHIN;
        if now < until {
            next = Some(until);
        } else {
            moves.end = None;
            window.dirty |= Dirty::CHROME;
        }
    }
    let folder = window.set.and_then(|set| engine.snapshot(set))?;
    if let Some(item) = window.focus {
        window.viewer.few.follow(item, &folder);
    }
    let set = window.viewer.few.of(folder);
    let moves = &mut window.viewer.moves;
    let since = match moves.since {
        Some((known, at)) if known == set.id => at,
        _ => {
            moves.since = Some((set.id, now));
            now
        }
    };
    // A folder has no item in focus at first.
    if window.focus.is_none() && window.mode != Mode::Browser {
        window.focus = find(&set, 0..set.len());
        window.dirty |= Dirty::CHROME | Dirty::MEDIA;
    }
    if let Some(index) = window.focus.and_then(|item| set.index_of(item)) {
        window.viewer.moves.last_index = index;
    }
    if window.viewer.moves.waiting.is_empty() {
        return next;
    }
    if is_too_early(window, &set, now) {
        let until = since + LISTING;
        return Some(next.map_or(until, |next: Instant| next.min(until)));
    }
    for to in std::mem::take(&mut window.viewer.moves.waiting) {
        step(window, &set, to, now, false);
    }
    // The end it may have met has a time of its own.
    Some(now + WRAP_WITHIN)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use fm_core::{EntryFlags, ItemDetails, Location, Row, StoreView, Version, ViewId};

    use super::*;
    use crate::state::Origin;

    struct Names(Vec<&'static str>);

    impl StoreView for Names {
        fn row(&self, slot: u32) -> Option<Row<'_>> {
            let name = self.0.get(slot as usize)?;
            Some(Row {
                name,
                kind: if name.contains('.') {
                    MediaKind::Image
                } else {
                    MediaKind::Folder
                },
                size: None,
                mtime_ns: None,
                flags: EntryFlags::empty(),
            })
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

    /// Slots in display order. The others are deleted.
    fn set(names: &[&'static str], order: &[u32]) -> SetSnapshot {
        let mut rank = vec![u32::MAX; names.len()];
        for (position, slot) in order.iter().enumerate() {
            rank[*slot as usize] = position as u32;
        }
        SetSnapshot {
            id: SetId(1),
            rev: 1,
            state: ListState::Complete,
            store: Arc::new(Names(names.to_vec())),
            order: order.into(),
            rank: rank.into(),
        }
    }

    fn window(slot: u32) -> WindowState {
        let from = Origin::System;
        let mut window = WindowState::new(ViewId(0), Mode::Viewer { from });
        window.set = Some(SetId(1));
        window.focus = Some(ItemId {
            set: SetId(1),
            slot,
        });
        window
    }

    fn slot(window: &WindowState) -> u32 {
        window.focus.unwrap().slot
    }

    #[test]
    fn the_end_needs_a_second_press_in_time() {
        let set = set(&["a.jpg", "b.jpg", "c.jpg"], &[0, 1, 2]);
        let mut window = window(1);
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        step(&mut window, &set, To::Next, at(0), false);
        assert_eq!((slot(&window), window.viewer.moves.end()), (2, None));
        step(&mut window, &set, To::Next, at(100), false);
        assert_eq!(
            (slot(&window), window.viewer.moves.end()),
            (2, Some(End::Last))
        );
        step(&mut window, &set, To::Next, at(1700), false);
        assert_eq!(slot(&window), 2, "too late");
        step(&mut window, &set, To::Next, at(2000), false);
        assert_eq!((slot(&window), window.viewer.moves.end()), (0, None));
        step(&mut window, &set, To::Previous, at(2100), false);
        step(&mut window, &set, To::Previous, at(2200), false);
        assert_eq!(slot(&window), 2);
    }

    #[test]
    fn a_held_key_and_the_setting_stop_at_the_end() {
        let set = set(&["a.jpg", "b.jpg"], &[0, 1]);
        let mut window = window(1);
        let now = Instant::now();
        for _ in 0..5 {
            let outcome = step(&mut window, &set, To::Next, now, true);
            assert_eq!((slot(&window), outcome), (1, Outcome::Ignored));
        }
        window.viewer.options.wrap = false;
        for _ in 0..3 {
            step(&mut window, &set, To::Next, now, false);
        }
        assert_eq!(slot(&window), 1);
    }

    #[test]
    fn folders_are_left_out() {
        let set = set(&["Alps", "Rome", "a.jpg", "b.jpg"], &[0, 1, 2, 3]);
        let mut window = window(3);
        let now = Instant::now();
        step(&mut window, &set, To::First, now, false);
        assert_eq!(slot(&window), 2);
        step(&mut window, &set, To::Previous, now, false);
        assert_eq!(slot(&window), 2);
        assert_eq!(window.viewer.moves.end(), Some(End::First));
    }

    #[test]
    fn a_deleted_item_gives_way_to_its_neighbours() {
        let names = ["a.jpg", "b.jpg", "c.jpg", "d.jpg"];
        for (to, expected) in [(To::Next, 2), (To::Previous, 0)] {
            let mut window = window(1);
            window.viewer.moves.last_index = 1;
            step(
                &mut window,
                &set(&names, &[0, 2, 3]),
                to,
                Instant::now(),
                false,
            );
            assert_eq!(slot(&window), expected);
        }
    }

    #[test]
    fn the_speed_is_that_of_the_last_moves() {
        let mut moves = Moves::default();
        let start = Instant::now();
        assert_eq!(moves.nav(false).items_per_second, 0.0);
        for index in 0..10 {
            moves.moved(To::Previous, start + Duration::from_millis(100 * index));
        }
        let nav = moves.nav(true);
        assert!((nav.items_per_second - 10.0).abs() < 0.01);
        assert_eq!((nav.direction, nav.held), (Direction::Backward, true));
        moves.moved(To::Next, start + Duration::from_secs(9));
        assert_eq!(moves.nav(false).items_per_second, 0.0);
    }
}
