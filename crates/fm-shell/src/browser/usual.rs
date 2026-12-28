//! The size and order that the last window had, for the next one.

use fm_config::BrowserView;
use fm_ui::grid::EDGES;

use super::{BrowserState, EDGE, KEYS};
use crate::keep;
use crate::redraw::Dirty;
use crate::state::WindowState;

/// Takes over the choices of the last run or the last window, once per window.
pub(crate) fn take(window: &mut WindowState) {
    let browser = &mut window.browser;
    if std::mem::replace(&mut browser.is_usual, true) {
        return;
    }
    let Some(kept) = keep::read(|state| state.view.clone()) else {
        return;
    };
    // A file from another version can have a size between two of ours.
    let nearest = |edge: &f32| (edge - kept.size as f32).abs();
    let by_distance = |a: &(usize, &f32), b: &(usize, &f32)| nearest(a.1).total_cmp(&nearest(b.1));
    if let Some((index, _)) = EDGES.iter().enumerate().min_by(by_distance) {
        browser.larger = index as isize - EDGE as isize;
    }
    let sort = &mut browser.view.sort;
    if let Some((key, ..)) = KEYS.iter().find(|(_, word, _)| *word == kept.sort) {
        sort.key = *key;
    }
    sort.descending = kept.descending;
    sort.folders_first = kept.folders_first;
    browser.view.hidden = kept.hidden;
}

/// Takes them over once more, after the settings page has changed them.
pub(crate) fn take_again(window: &mut WindowState) {
    window.browser.is_usual = false;
    take(window);
    window.dirty |= Dirty::BROWSER;
}

/// The user has changed something. Folders without a view of their own follow it.
pub(crate) fn keep(browser: &BrowserState) {
    let sort = &browser.view.sort;
    let word = KEYS.iter().find(|(key, ..)| *key == sort.key);
    let view = BrowserView {
        size: browser.edge() as u32,
        sort: word.map_or("name", |(_, word, _)| word).to_owned(),
        descending: sort.descending,
        folders_first: sort.folders_first,
        hidden: browser.view.hidden,
    };
    if keep::read(|state| state.view.as_ref() != Some(&view)) {
        keep::change(|state| state.view = Some(view));
    }
}
