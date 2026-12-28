//! Space shows a file large for a moment, and several chosen files open together.

use fm_core::{GridSource as _, ItemId, MediaKind, SetSnapshot};
use fm_ui::grid::Move;

use crate::browser;
use crate::commands::{CommandCx, Outcome, external};
use crate::redraw::Dirty;
use crate::state::{Mode, Origin, WindowState};
use crate::viewer::moves::{self, To};

/// The command `browse.look`: opens the short viewer, and closes it again. After `Ignored` the key
/// opens the folder in focus.
pub(crate) fn toggle(cx: &mut CommandCx<'_>) -> Outcome {
    match cx.window.mode {
        Mode::Look => {
            browser::return_to_grid(cx.window, cx.engine, cx.scale);
            return Outcome::Done;
        }
        Mode::Viewer { .. } => return Outcome::Ignored,
        Mode::Browser => {}
    }
    let Some(set) = browser::current(cx.window, cx.engine) else {
        return Outcome::Ignored;
    };
    let Some((item, kind)) = cx
        .window
        .focus
        .and_then(|item| Some((item, set.row(item)?.kind)))
        .filter(|(_, kind)| *kind != MediaKind::Folder)
    else {
        return Outcome::Ignored;
    };
    let several = several(cx.window, &set).filter(|items| items.contains(&item));
    if several.is_none() && external::open_other(cx, item, kind) {
        return Outcome::Done;
    }
    open(cx, item, &several.unwrap_or_default());
    cx.window.mode = Mode::Look;
    Outcome::Done
}

/// Opens all files of the selection. False when there are not several of them.
pub(crate) fn open_selection(cx: &mut CommandCx<'_>) -> bool {
    let set = browser::current(cx.window, cx.engine);
    let Some(items) = set.and_then(|set| several(cx.window, &set)) else {
        return false;
    };
    open(cx, items[0], &items);
    true
}

/// The file stays open in the viewer.
pub(crate) fn stay(cx: &mut CommandCx<'_>) -> Outcome {
    let from = Origin::Browser;
    cx.window.mode = Mode::Viewer { from };
    cx.window.dirty = Dirty::all();
    Outcome::Done
}

/// An arrow while the file is large. Several chosen files are gone through one by one, and
/// otherwise the arrow goes where it goes in the grid.
pub(crate) fn step(cx: &mut CommandCx<'_>, to: Move) -> Outcome {
    let Some(set) = browser::current(cx.window, cx.engine) else {
        return Outcome::Ignored;
    };
    let is_few = cx.window.viewer.few.is_on(set.id);
    let along = match to {
        Move::Left => To::Previous,
        Move::Right => To::Next,
        Move::First => To::First,
        Move::Last => To::Last,
        Move::Up | Move::PageUp if is_few => To::Previous,
        Move::Down | Move::PageDown if is_few => To::Next,
        Move::Up | Move::PageUp | Move::Down | Move::PageDown => {
            let at = cx.window.focus.and_then(|item| set.index_of(item));
            let Some(at) = at else {
                return Outcome::Ignored;
            };
            let next = row(&set, at, |at| cx.window.browser.grid.layout().go(at, to));
            return next.map_or(Outcome::Done, |next| {
                moves::go_to(cx.window, cx.engine, next, cx.now)
            });
        }
    };
    let is_repeat = cx.window.viewer.is_repeat;
    moves::go_on(cx.window, cx.engine, along, cx.now, is_repeat)
}

/// Goes on over folders, which have nothing to look at. `None` at the end of the grid.
fn row(set: &SetSnapshot, from: usize, go: impl Fn(usize) -> usize) -> Option<usize> {
    let mut at = from;
    loop {
        let next = go(at);
        if next == at {
            return None;
        }
        at = next;
        let kind = set.item_at(at).and_then(|item| Some(set.row(item)?.kind));
        if kind != Some(MediaKind::Folder) {
            return Some(at);
        }
    }
}

fn open(cx: &mut CommandCx<'_>, item: ItemId, several: &[ItemId]) {
    let from = browser::cell_rect(cx.window, cx.engine, item, cx.scale);
    browser::open_item(cx.window, item, from);
    if !several.is_empty() {
        cx.window.viewer.few.choose(several);
    }
}

/// What the viewer can show of the selection, in the order of the grid.
fn several(window: &WindowState, set: &SetSnapshot) -> Option<Vec<ItemId>> {
    let items = window.browser.grid.selection.items();
    let mut found: Vec<_> = items
        .filter_map(|item| {
            let kind = set.row(item)?.kind;
            let is_shown = !matches!(kind, MediaKind::Folder | MediaKind::Other);
            is_shown.then_some((set.index_of(item)?, item))
        })
        .collect();
    found.sort_unstable_by_key(|(index, _)| *index);
    (found.len() > 1).then(|| found.into_iter().map(|(_, item)| item).collect())
}
