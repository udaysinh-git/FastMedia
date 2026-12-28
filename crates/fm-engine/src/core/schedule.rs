//! From the demands of all views to the jobs of all threads.

use std::collections::HashMap;
use std::time::Duration;

use fm_cache::Standing;
use fm_core::{
    Cancel, DemandMode, EntryFlags, FocusNeed, FormatId, GridSource, ItemId, MediaKind, PlaceId,
    Quality, Size, SurfaceKey, TextureClass,
};

use super::picture::{OVERRUN, Role};
use super::{Core, PicId, Running};
use crate::job::{Job, JobId, Stage};
use crate::policy::{self, Pace, REST, REST_MEMORY, prefetch_input, rest_pixels};

/// Threads that may be given up in a session.
const MAX_ABANDONED: u32 = 2;

/// Work that some view has a use for.
#[derive(Clone, Copy, Debug)]
struct Want {
    pic: PicId,
    stage: Stage,
    lane: u8,
    distance: u32,
    focus: bool,
}

/// The same before the item has a picture.
struct Ask {
    item: ItemId,
    page: u32,
    stage: Stage,
    lane: u8,
    distance: u32,
    focus: bool,
    /// The engine wants it by itself, for an item at rest.
    ahead_of_time: bool,
}

impl Core {
    pub(super) fn schedule(&mut self, now: Duration) {
        self.timer = None;
        let wants = self.wants(now);
        self.give_up_stuck_threads(now);
        self.cancel_unwanted(now, &wants);
        self.assign_roles(&wants);
        self.dispatch(now, &wants);
    }

    fn wants(&mut self, now: Duration) -> Vec<Want> {
        let mut asks = Vec::new();
        for index in 0..self.views.len() {
            self.asks_of(now, index, &mut asks);
        }
        let mut wants: Vec<Want> = Vec::new();
        for ask in asks {
            let Some(pic) = self.picture_of(ask.item, ask.page) else {
                continue;
            };
            if ask.ahead_of_time && !self.may_have_full(pic) {
                continue;
            }
            wants.push(Want {
                pic,
                stage: ask.stage,
                lane: ask.lane,
                distance: ask.distance,
                focus: ask.focus,
            });
        }
        // The sort is stable, so the first view and the first pane win among equals.
        wants.sort_by_key(|want| (want.lane, want.distance));
        let mut joined: Vec<Want> = Vec::new();
        for want in wants {
            let same = joined
                .iter_mut()
                .find(|other| other.pic == want.pic && other.stage.same_kind(want.stage));
            match same {
                None => joined.push(want),
                Some(other) => {
                    other.focus |= want.focus;
                    // Two windows with different sizes share the larger one.
                    if let (Stage::Fit(a), Stage::Fit(b)) = (other.stage, want.stage) {
                        let size = Size::new(a.width.max(b.width), a.height.max(b.height));
                        other.stage = Stage::Fit(size);
                    }
                }
            }
        }
        joined
    }

    fn asks_of(&mut self, now: Duration, index: usize, asks: &mut Vec<Ask>) {
        let view = &self.views[index];
        let demand = &view.demand;
        let since = now.saturating_sub(view.focus_at);
        let (pace, change) = policy::pace(&demand.nav, since);
        let mut timers = vec![change];
        let lanes = policy::lanes(demand.mode);
        let fit = (!demand.canvas.is_empty()).then_some(Stage::Fit(demand.canvas));

        let calm = pace != Pace::Run;
        let looks_closely = matches!(demand.mode, DemandMode::Viewer | DemandMode::Compare)
            && !demand.media_playing
            && self.memory >= REST_MEMORY;
        let mut not_pictures = Vec::new();
        for focus in &demand.focus {
            let (item, page) = (focus.item, focus.page);
            match self.kind_of(item) {
                None | Some(MediaKind::Folder) => continue,
                Some(
                    MediaKind::Image | MediaKind::Other | MediaKind::Archive | MediaKind::Document,
                ) => {}
                Some(_) => {
                    not_pictures.push((item, page));
                    continue;
                }
            }
            // The next page of the same file, then the one before.
            let pages = self.pages_of(item, page);
            let around = [
                (page.checked_add(1), lanes.ahead),
                (page.checked_sub(1), lanes.behind),
            ];
            for (page, lane) in around {
                if let (Some(page), Some(stage), true) = (page, fit, calm)
                    && page < pages
                {
                    asks.push(Ask {
                        item,
                        page,
                        stage,
                        lane,
                        distance: 1,
                        focus: false,
                        ahead_of_time: false,
                    });
                }
            }
            let mut ask = |stage, lane, ahead_of_time| {
                asks.push(Ask {
                    item,
                    page,
                    stage,
                    lane,
                    distance: 0,
                    focus: true,
                    ahead_of_time,
                });
            };
            ask(Stage::Preview, lanes.preview, false);
            if calm {
                if let Some(fit) = fit {
                    ask(fit, lanes.fit, false);
                }
                // There are no tiles yet, so the whole picture stands in for them.
                if focus.need != FocusNeed::Fit {
                    ask(Stage::Full, lanes.full, false);
                } else if looks_closely && since >= REST {
                    ask(Stage::Full, lanes.full, true);
                } else if looks_closely {
                    timers.push(Some(REST));
                }
            }
        }

        let first = demand.focus.first().map(|focus| focus.item);
        let place = first.and_then(|item| Some((item, self.place_in_set(item)?)));
        let stage = if calm { fit } else { Some(Stage::Preview) };
        if let (Some((item, (at, len, whole))), Some(stage)) = (place, stage) {
            let playing_from = demand.media_playing.then(|| self.server_of(item)).flatten();
            let remote = self.server_of(item).is_some_and(|p| p != PlaceId::LOCAL);
            let reach = policy::reach(pace, demand.mode, remote);
            let around = policy::neighbours(at, len, whole, demand.nav.direction, reach);
            for (position, distance, ahead) in around {
                let Some(neighbour) = self.readable_neighbour(item, position) else {
                    continue;
                };
                if playing_from.is_some() && self.server_of(neighbour) == playing_from {
                    continue;
                }
                asks.push(Ask {
                    item: neighbour,
                    page: 0,
                    stage,
                    lane: if ahead { lanes.ahead } else { lanes.behind },
                    distance,
                    focus: false,
                    ahead_of_time: false,
                });
            }
        }

        let start = view.focus_at;
        for change in timers.into_iter().flatten() {
            self.wake_at(start + change);
        }
        for (item, page) in not_pictures {
            let format = self
                .name_of(item)
                .and_then(|name| FormatId::from_name(&name));
            if let Some(id) = self.picture_of(item, page) {
                self.reject(id, format);
            }
        }
    }

    /// How many pages a file has, once one of them was opened.
    fn pages_of(&self, item: ItemId, page: u32) -> u32 {
        let picture = self.items.get(&(item, page));
        let header = picture.and_then(|id| self.pics.get(id)?.header.as_ref());
        header.map_or(1, |header| header.pages)
    }

    fn kind_of(&self, item: ItemId) -> Option<MediaKind> {
        Some(self.sets.get(&item.set)?.snapshot.row(item)?.kind)
    }

    fn name_of(&self, item: ItemId) -> Option<String> {
        let row = self.sets.get(&item.set)?.snapshot.row(item)?;
        Some(row.name.to_owned())
    }

    fn server_of(&self, item: ItemId) -> Option<PlaceId> {
        let store = &self.sets.get(&item.set)?.snapshot.store;
        Some(store.location(item.slot)?.place)
    }

    /// The item at a position of the same set, when reading it ahead makes sense.
    fn readable_neighbour(&self, of: ItemId, position: usize) -> Option<ItemId> {
        let snapshot = &self.sets.get(&of.set)?.snapshot;
        let item = snapshot.item_at(position)?;
        let row = snapshot.row(item)?;
        let absent = EntryFlags::PLACEHOLDER | EntryFlags::DELETED;
        let small = row.size.is_none_or(|size| size <= prefetch_input());
        (row.kind == MediaKind::Image && !row.flags.intersects(absent) && small).then_some(item)
    }

    /// Whether the full picture is worth having before anybody asks for it.
    fn may_have_full(&self, id: PicId) -> bool {
        let size = self.pics.get(&id).and_then(|picture| picture.full_size());
        let max = self.gpu.as_ref().map(|gpu| gpu.uploader.limits().max_side);
        size.is_some_and(|size| {
            size.pixels() <= rest_pixels() && size.long_edge() <= max.unwrap_or(u32::MAX)
        })
    }

    pub(super) fn asks_for_full(&self, id: PicId) -> bool {
        let mut focus = self.views.iter().flat_map(|view| &view.demand.focus);
        focus.any(|f| f.need != FocusNeed::Fit && self.items.get(&(f.item, f.page)) == Some(&id))
    }

    fn cancel_unwanted(&mut self, now: Duration, wants: &[Want]) {
        for job in &mut self.jobs {
            let counts = |want: &Want| want.pic == job.pic && want.stage.same_kind(job.stage);
            let picture = self.pics.get_mut(&job.pic);
            if !job.is_live() || (picture.is_some() && wants.iter().any(counts)) {
                continue;
            }
            job.cancel.cancel();
            job.due = Some(now + OVERRUN);
            if let Some(picture) = picture
                && picture.job == Some(job.id)
            {
                picture.job = None;
            }
        }
    }

    /// Code that never looks at its deadline cannot be stopped. Its thread gets a successor.
    fn give_up_stuck_threads(&mut self, now: Duration) {
        while self.abandoned < MAX_ABANDONED {
            let stuck = |job: &Running| job.due.is_some_and(|due| now >= due);
            let Some(index) = self.jobs.iter().position(stuck) else {
                break;
            };
            let job = self.jobs.swap_remove(index);
            self.abandoned += 1;
            self.out.abandoned.push(job.slot);
            let Some(picture) = self.pics.get_mut(&job.pic) else {
                continue;
            };
            picture.only_as_focus = true;
            if picture.job == Some(job.id) {
                picture.job = None;
                job.cancel.cancel();
                self.given_up(job.pic, job.stage);
            }
        }
    }

    /// Tells each picture what it is there for, and the caches what may go first.
    fn assign_roles(&mut self, wants: &[Want]) {
        let mut roles: HashMap<PicId, Role> = HashMap::new();
        for want in wants {
            let role = roles.entry(want.pic).or_insert(Role::Near(want.distance));
            if want.focus {
                *role = Role::Focus;
            }
        }
        let mut retired = Vec::new();
        let mut standings: HashMap<SurfaceKey, Standing> = HashMap::new();
        let ids: Vec<PicId> = self.pics.keys().copied().collect();
        for id in ids {
            let role = roles.get(&id).copied().unwrap_or_default();
            let has_layers = self.pics.get(&id).is_some_and(|p| !p.layers.is_empty());
            let distance = match role {
                Role::Focus => Some(0),
                Role::Near(distance) => Some(distance),
                Role::None if has_layers => self.distance_from_focus(id),
                Role::None => None,
            };
            let on_gpu = self.gpu.is_some();
            let Some(picture) = self.pics.get_mut(&id) else {
                continue;
            };
            picture.role = role;
            if role != Role::Focus {
                picture.session = None;
            }
            let cache = &self.cache;
            picture
                .layers
                .retain(|layer| layer.texture.is_some() || cache.contains(&layer.key));

            let with_texture = picture.layers.iter().filter(|l| l.texture.is_some());
            let worth = |layer: &&super::picture::Layer| layer.worth();
            let best = with_texture.clone().max_by_key(worth).map(|l| l.key);
            let small = with_texture
                .filter(|layer| layer.quality < Quality::Full)
                .max_by_key(worth)
                .map(|layer| layer.key);
            for layer in &mut picture.layers {
                let key = Some(layer.key);
                let class = match role {
                    Role::Focus if key == best => TextureClass::Pinned,
                    // The full picture goes with the focus, this one stays for the way back.
                    Role::Focus if key == small && layer.quality == Quality::Fit => {
                        TextureClass::Neighbour
                    }
                    Role::Near(_) if key == small.or(best) => TextureClass::Neighbour,
                    _ => TextureClass::Idle,
                };
                if let Some(old) = layer.texture
                    && old != class
                {
                    layer.texture = Some(class);
                    if class == TextureClass::Idle {
                        retired.push(layer.key);
                    } else if let Some(gpu) = &self.gpu {
                        gpu.uploader.reclassify(&layer.key, class);
                    }
                }
                let standing = match (role, distance) {
                    (Role::Focus, _) if layer.texture.is_none() || !on_gpu => Standing::Pinned,
                    // The colour picker reads it.
                    (Role::Focus, _) => Standing::Near(0),
                    _ if layer.texture.is_some() => Standing::Spare,
                    (_, Some(distance)) => Standing::Near(distance),
                    (_, None) => Standing::Other,
                };
                standings.insert(layer.key, standing);
            }
        }
        self.retire(&retired);
        self.cache
            .rank(|key| standings.get(key).copied().unwrap_or(Standing::Other));
    }

    /// Steps from the nearest focus in a set on screen.
    fn distance_from_focus(&self, id: PicId) -> Option<u32> {
        let items = &self.pics.get(&id)?.items;
        let focus = self
            .views
            .iter()
            .filter_map(|view| view.demand.focus.first());
        focus
            .flat_map(|focus| {
                items.iter().filter_map(|item| {
                    let (at, ..) = self.place_in_set(focus.item)?;
                    let same_set = item.set == focus.item.set;
                    let (there, ..) = self.place_in_set(*item).filter(|_| same_set)?;
                    u32::try_from(at.abs_diff(there)).ok()
                })
            })
            .min()
    }

    fn dispatch(&mut self, now: Duration, wants: &[Want]) {
        for want in wants {
            let Some(picture) = self.pics.get(&want.pic) else {
                continue;
            };
            if picture.job.is_some() {
                continue;
            }
            if !want.focus && (picture.only_as_focus || picture.paused) {
                continue;
            }
            let Some(slot) = self.free_slot(want.focus) else {
                continue;
            };
            let better_follows = wants
                .iter()
                .any(|other| other.pic == want.pic && !other.stage.same_kind(Stage::Preview));
            let Some(work) = self.work_for(now, want.pic, want.stage, better_follows) else {
                continue;
            };
            let id = JobId(self.next_id());
            let Some(picture) = self.pics.get_mut(&want.pic) else {
                continue;
            };
            picture.job = Some(id);
            let cancel = Cancel::new();
            let class = if want.focus {
                TextureClass::Pinned
            } else {
                TextureClass::Neighbour
            };
            let job = Job {
                id,
                location: picture.location.clone(),
                page: picture.page,
                stage: want.stage,
                work,
                cancel: cancel.clone(),
                gpu: self.gpu.clone(),
                class,
                background: (!want.focus).then(|| self.cache.capacity() / 8),
                preview_optional: better_follows,
            };
            self.jobs.push(Running {
                id,
                pic: want.pic,
                stage: want.stage,
                slot,
                cancel,
                class,
                due: None,
            });
            self.out.jobs.push((slot, job));
        }
        if let Some(due) = self.jobs.iter().filter_map(|job| job.due).min()
            && self.abandoned < MAX_ABANDONED
        {
            self.wake_at(due);
        }
    }

    /// The focus has a thread of its own. When that one still works on an earlier picture, the
    /// focus goes to the front of the others.
    fn free_slot(&self, focus: bool) -> Option<usize> {
        let free = |slot: &usize| self.jobs.iter().all(|job| job.slot != *slot);
        let first = if focus { 0 } else { 1 };
        (first..=self.general).find(free)
    }
}
