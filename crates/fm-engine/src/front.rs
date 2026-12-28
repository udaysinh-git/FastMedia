//! What the interface reads, and the way changes get there.
//!
//! The scheduler collects changes in the [`Outbox`]. They reach the [`Front`] only in `drain`, so
//! that a frame sees one state from its start to its end.

use std::collections::HashMap;
use std::sync::{Arc, Weak};
use std::time::Duration;

use fm_core::{Decoded, ItemId, SetId, SetSnapshot, Size, ThumbBucket};

use crate::thumbs::KnownSet;
use crate::{Event, ItemView, ThumbFacts, ThumbHint, ThumbState};

#[derive(Clone, Default)]
pub(crate) struct FrontView {
    /// Without `pixels`.
    pub view: ItemView,
    /// Weak, so that the cache can free the memory while nobody drains.
    pub pixels: Weak<Decoded>,
}

#[derive(Default)]
pub(crate) struct Front {
    views: HashMap<ItemId, FrontView>,
    /// All that is not `Pending`.
    thumbs: HashMap<(ItemId, ThumbBucket), ThumbState>,
    durations: HashMap<ItemId, Duration>,
    facts: HashMap<ItemId, ThumbFacts>,
    sets: HashMap<SetId, Arc<SetSnapshot>>,
    known: HashMap<SetId, Arc<KnownSet>>,
}

/// Changes since the last `drain`.
#[derive(Default)]
pub(crate) struct Outbox {
    pub views: HashMap<ItemId, FrontView>,
    pub thumbs: HashMap<(ItemId, ThumbBucket), ThumbState>,
    pub durations: HashMap<ItemId, Duration>,
    pub facts: HashMap<ItemId, ThumbFacts>,
    /// `None` for a set that was closed.
    pub sets: HashMap<SetId, Option<Arc<SetSnapshot>>>,
    pub known: HashMap<SetId, Arc<KnownSet>>,
    events: Vec<Event>,
}

impl Outbox {
    /// Joins an event with an earlier one that says the same.
    pub fn push(&mut self, event: Event) {
        let known = &mut self.events;
        match &event {
            Event::ItemReady { item, quality } => {
                for old in known.iter_mut() {
                    if let Event::ItemReady {
                        item: i,
                        quality: q,
                    } = old
                        && i == item
                    {
                        *q = (*q).max(*quality);
                        return;
                    }
                }
            }
            Event::SetChanged { set, rev, change } => {
                for old in known.iter_mut() {
                    if let Event::SetChanged {
                        set: s,
                        rev: r,
                        change: c,
                    } = old
                        && s == set
                    {
                        *r = *rev;
                        *c = (*c).max(*change);
                        return;
                    }
                }
            }
            Event::FileProgress { op, progress } => {
                for old in known.iter_mut() {
                    if let Event::FileProgress { op: o, progress: p } = old
                        && o == op
                    {
                        p.clone_from(progress);
                        return;
                    }
                }
            }
            Event::ThumbsReady { set } => {
                let same = |old: &Event| matches!(old, Event::ThumbsReady { set: s } if s == set);
                if known.iter().any(same) {
                    return;
                }
            }
            _ => {}
        }
        known.push(event);
    }

    pub fn has_events(&self) -> bool {
        !self.events.is_empty()
    }

    pub fn append(&mut self, newer: Outbox) {
        self.views.extend(newer.views);
        self.thumbs.extend(newer.thumbs);
        self.durations.extend(newer.durations);
        self.facts.extend(newer.facts);
        self.sets.extend(newer.sets);
        self.known.extend(newer.known);
        for event in newer.events {
            self.push(event);
        }
    }

    pub fn deliver(self, front: &mut Front, events: &mut Vec<Event>) {
        front.views.extend(self.views);
        front.durations.extend(self.durations);
        front.facts.extend(self.facts);
        for (wanted, state) in self.thumbs {
            if state == ThumbState::Pending {
                front.thumbs.remove(&wanted);
            } else {
                front.thumbs.insert(wanted, state);
            }
        }
        front.known.extend(self.known);
        for (set, snapshot) in self.sets {
            match snapshot {
                Some(snapshot) => {
                    front.sets.insert(set, snapshot);
                }
                None => {
                    front.sets.remove(&set);
                    front.known.remove(&set);
                    front.views.retain(|item, _| item.set != set);
                    front.thumbs.retain(|(item, _), _| item.set != set);
                    front.durations.retain(|item, _| item.set != set);
                    front.facts.retain(|item, _| item.set != set);
                }
            }
        }
        events.extend(self.events);
    }
}

impl Front {
    pub fn snapshot(&self, set: SetId) -> Option<Arc<SetSnapshot>> {
        self.sets.get(&set).cloned()
    }

    pub fn thumb(&self, item: ItemId, bucket: ThumbBucket) -> ThumbState {
        let known = self.thumbs.get(&(item, bucket));
        known.copied().unwrap_or(ThumbState::Pending)
    }

    pub fn hint(&self, item: ItemId, bucket: ThumbBucket) -> Option<ThumbHint> {
        let known = self.known.get(&item.set)?;
        known.hint(self.sets.get(&item.set)?, item, bucket)
    }

    pub fn duration(&self, item: ItemId) -> Option<Duration> {
        let known = self.durations.get(&item).copied();
        known.or_else(|| self.stored_facts(item)?.1)
    }

    pub fn facts(&self, item: ItemId) -> ThumbFacts {
        let known = self.facts.get(&item).copied();
        known.unwrap_or_else(|| ThumbFacts {
            full_size: self.stored_facts(item).map(|(size, _)| size),
            trouble: None,
        })
    }

    fn stored_facts(&self, item: ItemId) -> Option<(Size, Option<Duration>)> {
        let known = self.known.get(&item.set)?;
        known.facts(self.sets.get(&item.set)?, item)
    }

    pub fn view(&self, item: ItemId) -> ItemView {
        let Some(front) = self.views.get(&item) else {
            return ItemView::default();
        };
        let mut view = front.view.clone();
        view.pixels = front.pixels.upgrade().map(|pixels| (*pixels).clone());
        view
    }
}

#[cfg(test)]
mod tests {
    use fm_core::Quality;

    use super::*;
    use crate::SetChange;

    #[test]
    fn events_about_the_same_thing_are_joined() {
        let set = SetId(1);
        let item = |slot| ItemId { set, slot };
        let ready = |slot, quality| Event::ItemReady {
            item: item(slot),
            quality,
        };
        let changed = |rev, change| Event::SetChanged { set, rev, change };
        let mut first = Outbox::default();
        first.push(ready(1, Quality::Fit));
        first.push(changed(2, SetChange::Appended));
        let mut second = Outbox::default();
        second.push(ready(1, Quality::Preview));
        second.push(ready(2, Quality::Preview));
        second.push(changed(3, SetChange::State));
        first.append(second);

        let mut events = Vec::new();
        first.deliver(&mut Front::default(), &mut events);
        assert!(matches!(
            events[..],
            [
                Event::ItemReady {
                    quality: Quality::Fit,
                    ..
                },
                Event::SetChanged {
                    rev: 3,
                    change: SetChange::Appended,
                    ..
                },
                Event::ItemReady {
                    item: ItemId { slot: 2, .. },
                    ..
                },
            ]
        ));
    }
}
