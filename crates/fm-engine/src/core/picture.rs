//! What is known about one picture: its stages, textures and errors.

use fm_core::tune;
use std::sync::{Arc, Weak};
use std::time::Duration;

use fm_cache::Standing;
use fm_core::{
    DecodeError, Decoded, FormatId, ItemId, Location, Orientation, Quality, Retry, Size,
    SurfaceKey, TextureClass, UploadError, Version, VfsError, VfsErrorKind,
};

use super::{Core, PicId, Running};
use crate::front::FrontView;
use crate::job::{Done, Header, JobId, Made, Outcome, Session, Stage, Upload, Work};
use crate::policy;
use crate::{Event, ItemView};

/// First wait before an upload is tried again. It doubles each time.
const UPLOAD_PAUSE: Duration = Duration::from_millis(50);
const UPLOAD_TRIES: u32 = 6;

/// How long a decoder may go on after its own limit or after a cancel.
pub(super) const OVERRUN: Duration = Duration::from_secs(5);
/// The deadline in `Limits::for_open`.
fn decode_limit() -> Duration {
    tune::DECODE_SECONDS.seconds()
}

/// What a picture is needed for at this moment.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub(super) enum Role {
    Focus,
    /// Steps from the focus.
    Near(u32),
    #[default]
    None,
}

/// One page of one file. Items in several sets can share it.
pub(super) struct Picture {
    pub location: Location,
    pub page: u32,
    pub items: Vec<ItemId>,
    pub role: Role,
    pub job: Option<JobId>,
    pub header: Option<Header>,
    pub session: Option<Box<Session>>,
    pub layers: Vec<Layer>,
    pub error: Option<Arc<DecodeError>>,
    /// Nothing can be shown, and trying again would not help.
    pub dead: bool,
    pub no_preview: bool,
    /// The preview was left out, since better pixels were close.
    pub preview_skipped: bool,
    pub full_failed: bool,
    /// Never read ahead: too large, or it has crashed a decoder.
    pub only_as_focus: bool,
    /// Not read ahead before the next focus, because there was no room for it.
    pub paused: bool,
}

/// The pixels of one stage, in main memory, on the GPU or both.
pub(super) struct Layer {
    pub key: SurfaceKey,
    pub quality: Quality,
    pub size: Size,
    pub orientation: Orientation,
    /// The canvas it was decoded for, however large the result is.
    pub made_for: Stage,
    pub texture: Option<TextureClass>,
    /// Failed uploads in a row, and when the next one may start.
    pub refusals: u32,
    pub upload_at: Option<Duration>,
}

impl Layer {
    /// Whether it shows all that `stage` asks for. `full` is in displayed orientation.
    pub(super) fn serves(&self, stage: Stage, full: Size) -> bool {
        match stage {
            Stage::Preview => true,
            Stage::Full => self.quality == Quality::Full || self.made_for == Stage::Full,
            Stage::Fit(_) if self.quality == Quality::Full || self.made_for == Stage::Full => true,
            Stage::Fit(canvas) => {
                let enough =
                    |made: Size| made.width >= canvas.width && made.height >= canvas.height;
                self.quality == Quality::Fit
                    && (matches!(self.made_for, Stage::Fit(made) if enough(made))
                        || policy::covers(
                            self.orientation.apply(self.size),
                            policy::fitted(full, canvas),
                        ))
            }
        }
    }

    /// Ends the wait after refusals. Without a device it goes on.
    fn retry_upload(&mut self) {
        if self.refusals > 0 {
            self.refusals = 0;
            self.upload_at = None;
        }
    }

    pub fn worth(&self) -> (Quality, u64) {
        (self.quality, self.size.pixels())
    }
}

impl Picture {
    pub fn new(location: Location, page: u32) -> Self {
        Self {
            location,
            page,
            items: Vec::new(),
            role: Role::None,
            job: None,
            header: None,
            session: None,
            layers: Vec::new(),
            error: None,
            dead: false,
            no_preview: false,
            preview_skipped: false,
            full_failed: false,
            only_as_focus: false,
            paused: false,
        }
    }

    pub fn full_size(&self) -> Option<Size> {
        self.header.as_ref().map(|header| header.full_size)
    }

    /// Forgets errors that may have gone away.
    pub fn try_again(&mut self) {
        let passing = match self.error.as_deref() {
            Some(DecodeError::Source(error)) => error.kind.retry() != Retry::Never,
            Some(DecodeError::OutOfMemory(_)) => true,
            _ => false,
        };
        if passing {
            self.forget_error();
        }
        self.layers.iter_mut().for_each(Layer::retry_upload);
    }

    pub fn forget_error(&mut self) {
        self.error = None;
        self.dead = false;
    }
}

impl Core {
    /// The picture of an item, or `None` when its place is unknown.
    pub(super) fn picture_of(&mut self, item: ItemId, page: u32) -> Option<PicId> {
        if let Some(id) = self.items.get(&(item, page)) {
            return Some(*id);
        }
        let snapshot = &self.sets.get(&item.set)?.snapshot;
        let location = snapshot.store.location(item.slot)?;
        let place = (location, page);
        let id = match self.places.get(&place) {
            Some(id) => *id,
            None => {
                let id = PicId(self.next_id() as u32);
                self.pics.insert(id, Picture::new(place.0.clone(), page));
                self.places.insert(place, id);
                id
            }
        };
        self.items.insert((item, page), id);
        self.pics.get_mut(&id)?.items.push(item);
        self.publish(id);
        Some(id)
    }

    /// What has to happen before `stage` is on screen. `None` when it is there or out of reach, or
    /// when an upload has to wait.
    pub(super) fn work_for(
        &mut self,
        now: Duration,
        id: PicId,
        stage: Stage,
        better_follows: bool,
    ) -> Option<Work> {
        let picture = self.pics.get(&id)?;
        let full = picture.full_size().unwrap_or_default();
        let on_gpu = self.gpu.is_some();
        let serving = |layer: &&Layer| layer.serves(stage, full);
        if on_gpu
            && picture
                .layers
                .iter()
                .filter(serving)
                .any(|l| l.texture.is_some())
        {
            return None;
        }
        let in_memory = picture
            .layers
            .iter()
            .filter(serving)
            .filter(|layer| self.cache.contains(&layer.key))
            .max_by_key(|layer| layer.worth());
        if let Some(layer) = in_memory {
            let (key, at) = (layer.key, layer.upload_at);
            if !on_gpu {
                return None;
            }
            if let Some(at) = at
                && now < at
            {
                if at != Duration::MAX {
                    self.wake_at(at);
                }
                return None;
            }
            let pixels = Arc::clone(self.cache.get(&key)?);
            return Some(Work::Upload(key, pixels));
        }
        let hopeless = match stage {
            Stage::Preview => picture.no_preview || (picture.preview_skipped && better_follows),
            Stage::Fit(_) => false,
            Stage::Full => picture.full_failed,
        };
        if hopeless || picture.dead {
            return None;
        }
        Some(Work::Decode(self.pics.get_mut(&id)?.session.take()))
    }

    pub(super) fn opened(&mut self, now: Duration, job: JobId, header: Header) {
        if let Some(memory) = header.memory {
            self.measured(memory);
        }
        let Some(job) = self.jobs.iter_mut().find(|j| j.id == job && j.is_live()) else {
            return;
        };
        job.due = Some(now + decode_limit() + OVERRUN);
        let id = job.pic;
        let Some(picture) = self.pics.get(&id) else {
            return;
        };
        if let Some(old) = &picture.header
            && old.key != header.key
        {
            self.drop_pixels(id);
        }
        let Some(picture) = self.pics.get_mut(&id) else {
            return;
        };
        self.keys.insert((header.key, picture.page), id);
        picture.header = Some(header);
        self.publish(id);
    }

    pub(super) fn done(&mut self, now: Duration, done: Done) {
        let Some(index) = self.jobs.iter().position(|job| job.id == done.job) else {
            // The thread was given up and is back after all.
            if let Outcome::Made(Made { key, .. }) = done.outcome {
                self.retire(&[key]);
            }
            return;
        };
        let job = self.jobs.swap_remove(index);
        let id = job.pic;
        let Some(picture) = self.pics.get_mut(&id) else {
            if let Outcome::Made(Made { key, .. }) = done.outcome {
                self.retire(&[key]);
            }
            return;
        };
        if picture.job == Some(job.id) {
            picture.job = None;
            picture.session = done.session;
        }
        let live = job.is_live();
        match done.outcome {
            Outcome::Made(made) => self.made(now, id, &job, made),
            Outcome::NoPreview => picture.no_preview = true,
            Outcome::PreviewLeftOut => picture.preview_skipped = true,
            Outcome::Skipped => picture.only_as_focus = true,
            Outcome::Uploaded(key, upload) => {
                let quality = picture
                    .layers
                    .iter()
                    .find(|layer| layer.key == key)
                    .map(|layer| layer.quality);
                self.upload_ended(now, id, key, upload, job.class);
                if let Some(quality) = quality
                    && self.has_texture(id, &key)
                {
                    self.ready(id, quality);
                }
            }
            Outcome::Failed(DecodeError::Cancelled) => {}
            Outcome::Failed(_) if !live => {}
            Outcome::Failed(error) => self.failed(id, job.stage, error),
        }
        if !live {
            self.check_textures(id);
        }
    }

    /// A cancelled upload takes its texture along. The next job may have found that texture on its
    /// way and counted on it.
    fn check_textures(&mut self, id: PicId) {
        let (Some(gpu), Some(picture)) = (&self.gpu, self.pics.get_mut(&id)) else {
            return;
        };
        let mut gone = false;
        for layer in &mut picture.layers {
            if layer.texture.is_some() && !gpu.uploader.resident(&layer.key) {
                layer.texture = None;
                gone = true;
            }
        }
        if gone {
            self.publish(id);
        }
    }

    fn made(&mut self, now: Duration, id: PicId, job: &Running, made: Made) {
        let Some(picture) = self.pics.get_mut(&id) else {
            return;
        };
        let expected = picture.header.as_ref().map(|header| header.key);
        if expected != Some(made.key.source) {
            // The file has changed in the meantime.
            self.retire(&[made.key]);
            return;
        }
        let decoded = &made.picture;
        let quality = decoded.quality;
        picture.layers.retain(|layer| layer.key != made.key);
        picture.layers.push(Layer {
            key: made.key,
            quality,
            size: decoded.base.size(),
            orientation: decoded.orientation,
            made_for: job.stage,
            texture: None,
            refusals: 0,
            upload_at: None,
        });
        let role = picture.role;
        let first_damage = made.damage.filter(|_| picture.error.is_none());
        let damage = first_damage.map(Arc::new);
        if let Some(error) = &damage {
            picture.error = Some(Arc::clone(error));
        }
        // The schedule after this step gives the final standing.
        let standing = match role {
            Role::Focus => Standing::Pinned,
            Role::Near(distance) => Standing::Near(distance),
            Role::None => Standing::Other,
        };
        self.cache
            .insert(made.key, made.picture, made.bytes, standing);
        if !matches!(made.upload, Upload::NoGpu) {
            self.upload_ended(now, id, made.key, made.upload, job.class);
        }
        let kept = self.cache.contains(&made.key) || self.has_texture(id, &made.key);
        if !kept && let Some(picture) = self.pics.get_mut(&id) {
            picture.paused = true;
        }
        self.ready(id, quality);
        if let Some(error) = damage {
            self.report(id, &error);
        }
    }

    fn has_texture(&self, id: PicId, key: &SurfaceKey) -> bool {
        self.pics.get(&id).is_some_and(|picture| {
            let mut layers = picture.layers.iter();
            layers.any(|layer| layer.key == *key && layer.texture.is_some())
        })
    }

    fn upload_ended(
        &mut self,
        now: Duration,
        id: PicId,
        key: SurfaceKey,
        upload: Upload,
        class: TextureClass,
    ) {
        let upload = match (upload, &self.gpu) {
            // The news that it is gone may have come before the news that it was there.
            (Upload::Done(generation), Some(gpu))
                if generation == gpu.generation && !gpu.uploader.resident(&key) =>
            {
                Upload::Refused(UploadError::OverBudget)
            }
            (upload, _) => upload,
        };
        let device = self.gpu.as_ref().map(|gpu| gpu.generation);
        let Some(picture) = self.pics.get_mut(&id) else {
            return;
        };
        let focus = picture.role == Role::Focus;
        let Some(layer) = picture.layers.iter_mut().find(|layer| layer.key == key) else {
            return;
        };
        match upload {
            Upload::NoGpu => {}
            Upload::Done(generation) => {
                if device == Some(generation) {
                    layer.texture = Some(class);
                    layer.refusals = 0;
                    layer.upload_at = None;
                }
            }
            Upload::Refused(UploadError::Cancelled) => {}
            Upload::Refused(UploadError::NotReady) => layer.upload_at = Some(Duration::MAX),
            Upload::Refused(error) if !focus => {
                tracing::debug!(%error, "no room for a neighbour");
                picture.paused = true;
            }
            Upload::Refused(error) => {
                layer.refusals += 1;
                let over_budget = error == UploadError::OverBudget;
                if layer.refusals < UPLOAD_TRIES {
                    // Frames that are still on their way can hold the memory.
                    let pause = UPLOAD_PAUSE * (1 << (layer.refusals - 1));
                    layer.upload_at = Some(now + pause);
                } else {
                    layer.upload_at = Some(Duration::MAX);
                    tracing::warn!(%error, "the picture does not reach the GPU");
                    if !over_budget {
                        // There is no kind for the GPU in `DecodeError`.
                        let error = DecodeError::Source(VfsError {
                            source: Some(error.into()),
                            ..VfsErrorKind::Other.into()
                        });
                        self.failed(id, Stage::Fit(Size::default()), error);
                    }
                }
            }
        }
    }

    fn failed(&mut self, id: PicId, stage: Stage, error: DecodeError) {
        let asked = self.asks_for_full(id);
        let Some(picture) = self.pics.get_mut(&id) else {
            return;
        };
        if matches!(error, DecodeError::Crashed | DecodeError::TimedOut) {
            picture.only_as_focus = true;
        }
        if stage == Stage::Full && !picture.layers.is_empty() {
            picture.full_failed = true;
            // Nobody has asked for the pixels that the engine wanted to have ready.
            if !asked {
                tracing::debug!(%error, "no full picture");
                return;
            }
        } else {
            picture.dead = true;
        }
        let error = Arc::new(error);
        picture.error = Some(Arc::clone(&error));
        self.report(id, &error);
    }

    /// The thread that works on `id` does not come back.
    pub(super) fn given_up(&mut self, id: PicId, stage: Stage) {
        self.failed(id, stage, DecodeError::TimedOut);
    }

    /// An item that no decoder of still pictures can open.
    pub(super) fn reject(&mut self, id: PicId, format: Option<FormatId>) {
        let known = self.pics.get(&id).is_none_or(|picture| picture.dead);
        if !known {
            let format = format.unwrap_or(FormatId::Unknown);
            let error = DecodeError::unsupported(format, "this is not a still picture");
            self.failed(id, Stage::Preview, error);
        }
    }

    fn report(&mut self, id: PicId, error: &Arc<DecodeError>) {
        self.publish(id);
        let items = self.pics.get(&id).map(|picture| picture.items.clone());
        for item in items.into_iter().flatten() {
            let error = Arc::clone(error);
            self.out.changes.push(Event::ItemFailed { item, error });
        }
    }

    fn ready(&mut self, id: PicId, quality: Quality) {
        self.publish(id);
        let items = self.pics.get(&id).map(|picture| picture.items.clone());
        for item in items.into_iter().flatten() {
            self.out.changes.push(Event::ItemReady { item, quality });
        }
    }

    /// The picture is in focus now. A page may have been read ahead, and nothing else would tell
    /// the window that it is there.
    pub(super) fn came(&mut self, id: PicId) {
        let Some(picture) = self.pics.get(&id) else {
            return;
        };
        let has_pages = picture.header.as_ref().is_some_and(|h| h.pages > 1);
        let shown = picture.layers.iter().filter(|l| l.texture.is_some());
        match shown.map(|layer| layer.quality).max() {
            Some(quality) if has_pages => self.ready(id, quality),
            _ => self.publish(id),
        }
    }

    /// Writes the state of a picture to where the interface reads it.
    pub(super) fn publish(&mut self, id: PicId) {
        let Some(picture) = self.pics.get(&id) else {
            return;
        };
        let best = |usable: &dyn Fn(&Layer) -> bool| {
            let layers = picture.layers.iter().filter(|layer| usable(layer));
            layers.max_by_key(|layer| layer.worth())
        };
        let surface = best(&|layer| layer.texture.is_some());
        let pixels = best(&|layer| self.cache.contains(&layer.key));
        let shown = surface.or(pixels);
        let front = FrontView {
            view: ItemView {
                surface: surface.map(|layer| layer.key),
                quality: surface.map(|layer| layer.quality),
                pixels: None,
                orientation: shown.map(|layer| layer.orientation).unwrap_or_default(),
                full_size: picture.full_size(),
                format: picture.header.as_ref().map(|header| header.format),
                is_animated: picture.header.as_ref().is_some_and(|h| h.is_animated),
                pages: picture.header.as_ref().map(|header| header.pages),
                progress: None,
                error: picture.error.clone(),
            },
            pixels: pixels
                .and_then(|layer| self.cache.peek(&layer.key))
                .map_or_else(Weak::<Decoded>::new, Arc::downgrade),
        };
        for item in &picture.items {
            if self.page_of(*item) == picture.page {
                self.out.changes.views.insert(*item, front.clone());
            }
        }
    }

    /// The page of an item that is on screen.
    fn page_of(&self, item: ItemId) -> u32 {
        let mut focus = self.views.iter().flat_map(|view| &view.demand.focus);
        focus.find(|f| f.item == item).map_or(0, |f| f.page)
    }

    /// The renderer has dropped these textures.
    pub(super) fn evicted(&mut self, keys: &[SurfaceKey]) {
        for key in keys {
            let Some(&id) = self.keys.get(&(key.source, key.page)) else {
                continue;
            };
            let Some(picture) = self.pics.get_mut(&id) else {
                continue;
            };
            if let Some(layer) = picture.layers.iter_mut().find(|layer| layer.key == *key)
                && layer.texture.take().is_some()
            {
                // Without the pause neighbours would push each other out for ever.
                picture.paused |= matches!(picture.role, Role::Near(_));
                self.publish(id);
            }
        }
        // There may be room again.
        for picture in self.pics.values_mut() {
            for layer in &mut picture.layers {
                layer.retry_upload();
            }
        }
    }

    /// The device has changed or is gone.
    pub(super) fn forget_textures(&mut self) {
        self.forget_thumb_textures();
        for id in self.pics.keys().copied().collect::<Vec<_>>() {
            let Some(picture) = self.pics.get_mut(&id) else {
                continue;
            };
            picture.paused = false;
            for layer in &mut picture.layers {
                layer.texture = None;
                layer.refusals = 0;
                layer.upload_at = None;
            }
            self.publish(id);
        }
    }

    pub(super) fn retire(&self, keys: &[SurfaceKey]) {
        if let (Some(gpu), false) = (&self.gpu, keys.is_empty()) {
            gpu.uploader.retire(keys);
        }
    }

    /// The file has another content now.
    pub(super) fn drop_pixels(&mut self, id: PicId) {
        let Some(picture) = self.pics.get_mut(&id) else {
            return;
        };
        let layers = std::mem::take(&mut picture.layers);
        picture.no_preview = false;
        picture.preview_skipped = false;
        picture.full_failed = false;
        picture.only_as_focus = false;
        picture.session = None;
        picture.forget_error();
        if let Some(header) = picture.header.take() {
            self.keys.remove(&(header.key, picture.page));
        }
        let keys: Vec<SurfaceKey> = layers.iter().map(|layer| layer.key).collect();
        for key in &keys {
            self.cache.remove(key);
        }
        self.retire(&keys);
    }

    /// A listing has seen this version of the file.
    pub(super) fn check_version(&mut self, id: PicId, seen: &Version) {
        let Some(picture) = self.pics.get(&id) else {
            return;
        };
        let Some(header) = &picture.header else {
            return;
        };
        let have = &header.version;
        let differs =
            |a: Option<i128>, b: Option<i128>| matches!((a, b), (Some(a), Some(b)) if a != b);
        let changed = differs(have.size.map(i128::from), seen.size.map(i128::from))
            || differs(have.mtime_ns.map(i128::from), seen.mtime_ns.map(i128::from))
            || matches!((&have.etag, &seen.etag), (Some(a), Some(b)) if a != b);
        if changed {
            self.start_over(id);
        }
    }

    fn start_over(&mut self, id: PicId) {
        let job = self.pics.get(&id).and_then(|picture| picture.job);
        if let Some(job) = self.jobs.iter().find(|running| Some(running.id) == job) {
            job.cancel.cancel();
        }
        self.drop_pixels(id);
        if let Some(picture) = self.pics.get_mut(&id) {
            picture.job = None;
        }
        self.publish(id);
    }

    pub(super) fn decode_again(&mut self) {
        for id in self.pics.keys().copied().collect::<Vec<_>>() {
            self.start_over(id);
        }
    }

    /// Removes a picture that belongs to no item any more.
    pub(super) fn forget(&mut self, id: PicId) {
        self.drop_pixels(id);
        if let Some(picture) = self.pics.remove(&id) {
            if let Some(job) = self.jobs.iter().find(|job| Some(job.id) == picture.job) {
                job.cancel.cancel();
            }
            self.places.remove(&(picture.location, picture.page));
        }
    }
}
