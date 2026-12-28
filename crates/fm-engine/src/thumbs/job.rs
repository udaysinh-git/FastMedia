//! Makes one thumbnail on a decode thread: from the store, from the version that the file holds, or
//! from the picture.

use std::sync::Arc;
use std::time::Duration;

use fm_cache::{StoredThumb, ThumbStore, Tier};
use fm_core::{
    Cancel, DecodeCtx, DecodeError, Limits, Location, MediaKind, PixelBuf, Size, SourceKey,
    SurfaceKey, SurfaceStage, TextureClass, ThumbBucket, UploadError, Version,
};
use fm_decode::{decode_thumb, embedded_thumb, pack_thumb, shrink_thumb, unpack_thumb};

use crate::job::{Bench, Gpu, JobId, Stage, Texture, output_bytes, scaled};
use crate::policy::PREFETCH_INPUT;
use crate::{MediaThumbs, media_thumbs};

pub(crate) struct ThumbJob {
    pub id: JobId,
    pub location: Location,
    /// Of the listing. When it has size and date, the store is asked before the file is opened.
    pub version: Option<Version>,
    pub bucket: ThumbBucket,
    pub cancel: Cancel,
    pub gpu: Gpu,
    pub store: Option<Arc<dyn ThumbStore>>,
    /// Makes the picture when the file is not one itself.
    pub media: Option<(Arc<dyn MediaThumbs>, MediaKind)>,
}

pub(crate) struct ThumbDone {
    pub job: JobId,
    pub outcome: ThumbOutcome,
    /// Of a film.
    pub duration: Option<Duration>,
}

pub(crate) enum ThumbOutcome {
    /// On the device with this generation.
    Ready(SurfaceKey, u32),
    NoRoom,
    Cancelled,
    Failed,
}

pub(crate) fn run(job: &ThumbJob, bench: &Bench) -> ThumbDone {
    let made = match &job.media {
        Some((media, kind)) => media_thumbs::make(job, &**media, *kind, bench),
        None => make(job, bench).map(|outcome| (outcome, None)),
    };
    let (outcome, duration) = made.unwrap_or_else(|error| match error {
        DecodeError::Cancelled => (ThumbOutcome::Cancelled, None),
        error => {
            tracing::debug!(%error, location = ?job.location, "no thumbnail");
            (ThumbOutcome::Failed, None)
        }
    });
    ThumbDone {
        job: job.id,
        outcome,
        duration,
    }
}

fn make(job: &ThumbJob, bench: &Bench) -> Result<ThumbOutcome, DecodeError> {
    let tier = Tier::of(job.bucket);
    let mut limits = Limits::for_thumbnail();
    limits.max_input_bytes = PREFETCH_INPUT;
    let listed = job.version.as_ref().filter(|version| is_exact(version));
    if let Some(version) = listed
        && let Some(done) = job.stored(version, tier, bench)?
    {
        return Ok(done);
    }

    let source = bench
        .outside
        .open_thumb(&job.location, limits.max_input_bytes, &job.cancel)?;
    let version = source.version().clone();
    if listed != Some(&version)
        && let Some(done) = job.stored(&version, tier, bench)?
    {
        return Ok(done);
    }
    let path = job.location.path.to_string_lossy();
    let name = path.rsplit(['/', '\\']).next();
    // The time for reading does not count against the decoder.
    limits.deadline = Limits::for_thumbnail().deadline;
    let ctx = DecodeCtx::new(&job.cancel, &limits);
    let mut opened = fm_decode::open(&source, name, &ctx)?;
    let info = opened.reader.info().clone();
    let reader = &mut *opened.reader;
    let thumb = match embedded_thumb(reader, job.bucket.edge(), tier.edge(), &ctx)? {
        Some(thumb) => thumb,
        None => {
            let area = Size::new(2 * tier.edge(), 2 * tier.edge());
            let stage = Stage::Fit(area);
            let needed = output_bytes(&info, scaled(opened.decoder, info.format), stage);
            let needed = needed.min(limits.max_output_bytes);
            let _reserved = bench.budget.reserve(needed, false, &job.cancel)?;
            limits.deadline = Limits::for_thumbnail().deadline;
            let ctx = DecodeCtx::new(&job.cancel, &limits);
            decode_thumb(reader, tier.edge(), &ctx)?
        }
    };
    let ctx = DecodeCtx::new(&job.cancel, &limits);
    let small = shrink_thumb(&thumb.pixels, job.bucket.edge(), &ctx)?;
    let outcome = job.upload(job.key(&version), &small, bench)?;

    let made = thumb.pixels.size().long_edge();
    let complete = made >= tier.edge().min(thumb.full_size.long_edge());
    if let Some(store) = &job.store
        && complete
        && is_exact(&version)
    {
        let stored = StoredThumb {
            full_size: thumb.full_size,
            data: pack_thumb(&thumb.pixels),
        };
        store.put(&job.key(&version).source, tier, &stored);
    }
    Ok(outcome)
}

/// Without size and date a changed file would keep its old thumbnail.
pub(crate) fn is_exact(version: &Version) -> bool {
    version.size.is_some() && (version.mtime_ns.is_some() || version.etag.is_some())
}

impl ThumbJob {
    pub fn key(&self, version: &Version) -> SurfaceKey {
        let place = self.location.place.0.to_le_bytes();
        SurfaceKey {
            source: SourceKey::new(&place, &self.location, version),
            page: 0,
            stage: SurfaceStage::Thumb(self.bucket),
        }
    }

    /// The thumbnail of this version when it is on the GPU or in the store.
    fn stored(
        &self,
        version: &Version,
        tier: Tier,
        bench: &Bench,
    ) -> Result<Option<ThumbOutcome>, DecodeError> {
        let key = self.key(version);
        if self.gpu.uploader.resident(&key) {
            return Ok(Some(ThumbOutcome::Ready(key, self.gpu.generation)));
        }
        let Some(store) = self.store.as_ref().filter(|_| is_exact(version)) else {
            return Ok(None);
        };
        let Some(stored) = store.get(&key.source, tier) else {
            return Ok(None);
        };
        let limits = Limits::for_thumbnail();
        let ctx = DecodeCtx::new(&self.cancel, &limits);
        let pixels = unpack_thumb(stored.data, &ctx)
            .and_then(|pixels| shrink_thumb(&pixels, self.bucket.edge(), &ctx));
        match pixels {
            Ok(pixels) => self.upload(key, &pixels, bench).map(Some),
            Err(DecodeError::Cancelled) => Err(DecodeError::Cancelled),
            // A damaged file is replaced by the new thumbnail.
            Err(_) => Ok(None),
        }
    }

    pub fn upload(
        &self,
        key: SurfaceKey,
        pixels: &PixelBuf,
        bench: &Bench,
    ) -> Result<ThumbOutcome, DecodeError> {
        let texture = Texture {
            key,
            pixels,
            mips: false,
            class: TextureClass::Thumb,
        };
        let result = bench
            .outside
            .upload(&*self.gpu.uploader, texture, &self.cancel);
        match result {
            Ok(()) => Ok(ThumbOutcome::Ready(key, self.gpu.generation)),
            Err(UploadError::Cancelled) => Err(DecodeError::Cancelled),
            Err(error) => {
                tracing::debug!(%error, "no room for a thumbnail");
                Ok(ThumbOutcome::NoRoom)
            }
        }
    }
}
