//! The names of the open folder, for `/`. A small folder is searched at once, a large one on a
//! worker, and until its answer is there the old rows stay.

use std::ops::Range;
use std::sync::{Arc, Mutex, PoisonError};

use egui::Context;
use fm_core::{GridSource as _, ItemId, SetSnapshot};

use super::find::{Folded, Typed};
use crate::startup::spawn;

/// Searched while the user waits, which takes less than a millisecond.
const AT_ONCE: usize = 2000;
/// Nobody scrolls further.
const MOST: usize = 200;

#[derive(Clone, Debug)]
pub(super) struct Name {
    pub item: ItemId,
    pub name: String,
    pub lit: Vec<Range<usize>>,
}

#[derive(Default)]
struct Shared {
    /// The newest question. The worker goes on until it has answered it.
    wanted: Option<(Arc<SetSnapshot>, String)>,
    is_running: bool,
    answer: Option<Vec<Name>>,
}

#[derive(Default)]
pub(super) struct Files(Arc<Mutex<Shared>>);

impl Files {
    /// The names that fit, or `None` when the answer comes later.
    pub fn ask(&self, set: &Arc<SetSnapshot>, typed: &str, ctx: &Context) -> Option<Vec<Name>> {
        if set.len() <= AT_ONCE {
            return Some(search(set, typed));
        }
        let mut shared = lock(&self.0);
        shared.wanted = Some((Arc::clone(set), typed.to_owned()));
        shared.answer = None;
        if std::mem::replace(&mut shared.is_running, true) {
            return None;
        }
        drop(shared);
        let (all, ctx) = (Arc::clone(&self.0), ctx.clone());
        let started = spawn("palette", move || {
            loop {
                let Some((set, typed)) = lock(&all).wanted.take() else {
                    lock(&all).is_running = false;
                    return;
                };
                let names = search(&set, &typed);
                let mut shared = lock(&all);
                if shared.wanted.is_some() {
                    continue;
                }
                shared.answer = Some(names);
                shared.is_running = false;
                drop(shared);
                ctx.request_repaint();
                return;
            }
        });
        if let Err(error) = started {
            lock(&self.0).is_running = false;
            tracing::warn!(%error, "cannot search the names");
        }
        None
    }

    /// The answer of the worker, once.
    pub fn answer(&self) -> Option<Vec<Name>> {
        lock(&self.0).answer.take()
    }
}

fn lock(shared: &Mutex<Shared>) -> std::sync::MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

fn search(set: &SetSnapshot, typed: &str) -> Vec<Name> {
    let typed = Typed::new(typed);
    let items = (0..set.len()).filter_map(|index| set.item_at(index));
    let named = items.filter_map(|item| Some((item, set.row(item)?.name)));
    if typed.is_empty() {
        let first = named.take(MOST).map(|(item, name)| Name {
            item,
            name: name.to_owned(),
            lit: Vec::new(),
        });
        return first.collect();
    }
    let mut found: Vec<_> = named
        .filter_map(|(item, name)| {
            let found = Folded::new(name).find(&typed, None)?;
            Some((found.rank, item, name, found.lit))
        })
        .collect();
    // Stable, so names of one rank keep the order of the folder.
    found.sort_by_key(|(rank, ..)| *rank);
    let first = found.into_iter().take(MOST);
    first
        .map(|(_, item, name, lit)| Name {
            item,
            name: name.to_owned(),
            lit,
        })
        .collect()
}
