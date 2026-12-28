//! Thumbnails that the store has. They lie side by side on the disk, so one job reads many, and
//! the interface hears of them once.

use std::time::Duration;

use fm_core::{
    GridSource, ItemId, Location, MediaKind, SurfaceKey, TextureDesc, ThumbBucket, UploadError,
    Version,
};

use super::job::{Maker, ThumbDone, ThumbJob, ThumbOutcome, is_exact, thumb_desc, thumb_key};
use super::{Core, Pace, Running, State, Wanted};
use crate::job::Gpu;

/// One read, on one thread.
const BATCH: usize = 16;
/// Bytes of textures that are kept ready around the screen: 1,300 pictures of 160, 320 of 320.
const NEARBY: usize = 32 << 20;
/// They are read when nothing has been missing for this long.
const CALM: Duration = Duration::from_millis(150);

#[derive(Clone)]
pub(crate) struct StoredFile {
    pub wanted: Wanted,
    location: Location,
    version: Version,
}

/// What a read has brought for one item.
pub(crate) type StoredDone = (Wanted, ThumbOutcome, Option<Duration>);

pub(super) fn run(job: &ThumbJob, files: &[StoredFile]) -> ThumbDone {
    let tier = fm_cache::Tier::of(job.bucket);
    let (mut more, mut found) = (Vec::new(), Vec::new());
    for file in files {
        if job.cancel.is_cancelled() {
            break;
        }
        let of_file = ThumbJob {
            location: file.location.clone(),
            maker: Maker::Decoder,
            ..job.clone()
        };
        if fm_core::trace::is_on() {
            let name = file.location.path.to_string_lossy().into();
            fm_core::trace::set_subject(Some(name));
        }
        let mut span = fm_core::trace::span(fm_core::trace::Stage::Thumb);
        let stored = of_file.stored(&file.version, tier);
        if stored.is_none() {
            // Another job makes it.
            span.fail(&"cancelled");
        }
        drop(span);
        match stored {
            Some(stored) => {
                let key = thumb_key(&file.location, &file.version, job.bucket);
                let desc = thumb_desc(key, stored.size, stored.has_alpha);
                found.push((file.wanted, desc, stored));
            }
            None => more.push((file.wanted, ThumbOutcome::Failed, None)),
        }
    }
    let pictures: Vec<(TextureDesc, &[u8])> = found
        .iter()
        .map(|(_, desc, stored)| (desc.clone(), &*stored.blocks))
        .collect();
    let uploading = fm_core::trace::span(fm_core::trace::Stage::Upload);
    let uploaded = job.gpu.uploader.upload_all(&pictures);
    drop(uploading);
    if let Err(error) = &uploaded
        && !matches!(error, UploadError::NotReady)
    {
        tracing::debug!(%error, "no room for thumbnails from the store");
    }
    more.extend(found.iter().map(|(wanted, desc, stored)| {
        let outcome = match uploaded.is_ok() || job.gpu.uploader.resident(&desc.key) {
            true => ThumbOutcome::Ready(desc.key, job.gpu.generation),
            false => ThumbOutcome::NoRoom,
        };
        (*wanted, outcome, stored.duration)
    }));
    ThumbDone {
        job: job.id,
        outcome: ThumbOutcome::Cancelled,
        duration: None,
        facts: Default::default(),
        more,
    }
}

impl Core {
    /// The index of the store has the wanted size of this very file.
    pub(super) fn is_stored(&self, wanted: &Wanted) -> bool {
        let (item, bucket) = *wanted;
        let Some(set) = self.sets.get(&item.set) else {
            return false;
        };
        !self.thumbs.not_stored.contains(wanted)
            && set.memory.has(&set.snapshot, item, bucket)
            && self.stored_file(wanted).is_some()
    }

    fn stored_file(&self, wanted: &Wanted) -> Option<StoredFile> {
        let snapshot = &self.sets.get(&wanted.0.set)?.snapshot;
        // These are stored under another version than that of the listing.
        let row = snapshot.row(wanted.0);
        row.filter(|row| row.kind != MediaKind::Folder && self.thumbs.kinds.has(row.kind))?;
        let slot = wanted.0.slot;
        Some(StoredFile {
            wanted: *wanted,
            location: snapshot.store.location(slot)?,
            version: snapshot.store.version(slot).filter(is_exact)?,
        })
    }

    /// Starts reads for all of `wanted` that are stored, as far as there are threads.
    pub(super) fn read_stored(
        &mut self,
        wanted: impl Iterator<Item = Wanted>,
        threads: usize,
        gpu: &Gpu,
    ) {
        let files: Vec<StoredFile> = wanted
            .filter(|wanted| self.is_missing(wanted) && self.is_stored(wanted))
            .filter_map(|wanted| self.stored_file(&wanted))
            .collect();
        let size = files.len().div_ceil(threads.max(1)).clamp(1, BATCH);
        for batch in
            files.chunk_by(|a, b| (a.wanted.0.set, a.wanted.1) == (b.wanted.0.set, b.wanted.1))
        {
            for batch in batch.chunks(size) {
                let Some(slot) = self.thumb_slot(self.thumb_slots(threads)) else {
                    return;
                };
                self.start_thumb(batch[0].wanted, slot, Maker::Stored(batch.to_vec()), gpu);
            }
        }
    }

    fn is_missing(&self, wanted: &Wanted) -> bool {
        let thumbs = &self.thumbs;
        !thumbs.known.contains_key(wanted) && !thumbs.running.iter().any(|job| job.is_about(wanted))
    }

    /// When nothing is missing on screen and next to it: more of the folder, outwards from the
    /// screen, one read at a time. A scroll then finds its pictures on the GPU.
    /// Not at once, or the copies to the GPU would fill the frames in which the screen appears.
    pub(crate) fn read_nearby(&mut self, now: Duration) {
        let Some(gpu) = self.gpu.clone().filter(|_| self.thumbs.is_calm) else {
            self.thumbs.calm_since = None;
            return;
        };
        let start = *self.thumbs.calm_since.get_or_insert(now) + CALM;
        if now < start {
            self.wake_at(start);
            return;
        }
        if self
            .thumbs
            .running
            .iter()
            .any(|job| job.pace == Pace::Stored)
        {
            return;
        }
        let mut batch = Vec::new();
        for (range, nav) in self.shown_ranges() {
            let Some(set) = self.sets.get(&range.set) else {
                continue;
            };
            let edge = range.bucket.edge() as usize;
            let most = NEARBY / (edge * edge);
            let len = set.snapshot.len();
            let end = range.items.end.min(len);
            let start = range.items.start.min(end);
            if nav.held || nav.items_per_second > 0.0 {
                continue;
            }
            let steps = 0..most.saturating_sub(end - start).div_ceil(2);
            let places =
                steps.flat_map(|step| [end.checked_add(step), start.checked_sub(step + 1)]);
            batch = places
                .flatten()
                .filter_map(|at| Some((set.snapshot.item_at(at)?, range.bucket)))
                .filter(|wanted| self.is_missing(wanted) && self.is_stored(wanted))
                .take(BATCH)
                .collect();
            if !batch.is_empty() {
                break;
            }
        }
        self.read_stored(batch.into_iter(), 1, &gpu);
    }

    /// Whether a picture of the first screen is about to come from the store.
    pub(super) fn waits_for_stored(&self, items: impl Iterator<Item = Wanted>) -> bool {
        let mut items = items.filter(|wanted| !self.thumbs.known.contains_key(wanted));
        items.any(|wanted| self.is_stored(&wanted))
    }

    pub(super) fn store_read(&mut self, job: &Running, done: Vec<StoredDone>) {
        for wanted in &job.also {
            // Also when the thread has crashed, or it would be tried for ever.
            let is_done = done.iter().any(|(done, ..)| done == wanted);
            if !is_done && !job.cancel.is_cancelled() {
                self.thumbs.not_stored.insert(*wanted);
            }
        }
        for (wanted, outcome, duration) in done {
            let state = match outcome {
                ThumbOutcome::Ready(key, generation) => {
                    if !self.is_on_gpu(&key, generation) {
                        continue;
                    }
                    State::Ready(key)
                }
                ThumbOutcome::NoRoom => State::NoRoom,
                _ => {
                    self.thumbs.not_stored.insert(wanted);
                    continue;
                }
            };
            if let Some(duration) = duration {
                self.out.changes.durations.insert(wanted.0, duration);
            }
            let version = self.version_of(wanted.0);
            self.thumbs.soft.remove(&wanted);
            self.know(wanted, state, version);
        }
    }

    fn version_of(&self, item: ItemId) -> Option<Version> {
        self.sets.get(&item.set)?.snapshot.store.version(item.slot)
    }

    pub(super) fn is_on_gpu(&self, key: &SurfaceKey, generation: u32) -> bool {
        let gpu = self.gpu.as_ref();
        gpu.is_some_and(|gpu| gpu.generation == generation && gpu.uploader.resident(key))
    }
}

/// Positions and size of the first screen as thumbnails.
pub(super) fn first_wanted(
    set: &fm_core::SetSnapshot,
    items: std::ops::Range<usize>,
    bucket: ThumbBucket,
) -> impl Iterator<Item = Wanted> {
    let items = items.start.min(set.len())..items.end.min(set.len());
    items.filter_map(move |at| Some((set.item_at(at)?, bucket)))
}
