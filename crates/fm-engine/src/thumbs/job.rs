//! Makes one thumbnail on a decode thread: from the store, from the version that the file holds, or
//! from the picture.

use std::sync::Arc;
use std::time::Duration;

use fm_cache::{StoredThumb, ThumbStore, Tier};
use fm_core::{
    ByteSource, Cancel, DecodeCtx, DecodeError, Limits, Location, MediaKind, PixelBuf, Size,
    SourceKey, SurfaceKey, SurfaceStage, TextureClass, ThumbBucket, UploadError, Version,
};
use fm_decode::{decode_thumb, embedded_thumb, pack_thumb, shrink_thumb, unpack_thumb};

use crate::job::{Bench, Gpu, JobId, Stage, Texture, output_bytes, scaled};
use crate::policy::PREFETCH_INPUT;
use crate::thumbs::folder::FolderJob;
use crate::{MediaThumbs, media_thumbs};

#[derive(Clone)]
pub(crate) struct ThumbJob {
    pub id: JobId,
    pub location: Location,
    /// Of the listing. When it has size and date, the store is asked before the file is opened.
    pub version: Option<Version>,
    pub bucket: ThumbBucket,
    pub cancel: Cancel,
    pub gpu: Gpu,
    pub store: Option<Arc<dyn ThumbStore>>,
    pub maker: Maker,
}

/// Where the picture comes from.
#[derive(Clone)]
pub(crate) enum Maker {
    Decoder,
    Media(Arc<dyn MediaThumbs>, MediaKind),
    Folder(FolderJob),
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

/// As it is stored: with the long edge of a tier, unless the file has no more.
pub(crate) struct Picture {
    pub pixels: Arc<PixelBuf>,
    pub full_size: Size,
    pub duration: Option<Duration>,
}

pub(crate) fn run(job: &ThumbJob, bench: &Bench) -> ThumbDone {
    let (outcome, duration) = make(job, bench).unwrap_or_else(|error| match error {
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

fn make(job: &ThumbJob, bench: &Bench) -> Result<(ThumbOutcome, Option<Duration>), DecodeError> {
    let ready = |key| ThumbOutcome::Ready(key, job.gpu.generation);
    // The length of a film is in the store, not on the GPU.
    if matches!(job.maker, Maker::Decoder)
        && let Some(version) = &job.version
        && is_exact(version)
        && job.gpu.uploader.resident(&job.key(version))
    {
        return Ok((ready(job.key(version)), None));
    }
    let (version, picture) = job.picture(Tier::of(job.bucket), bench)?;
    let key = job.key(&version);
    if job.gpu.uploader.resident(&key) {
        return Ok((ready(key), picture.duration));
    }
    let limits = Limits::for_thumbnail();
    let ctx = DecodeCtx::new(&job.cancel, &limits);
    let small = shrink_thumb(&picture.pixels, job.bucket.edge(), &ctx)?;
    Ok((job.upload(key, &small, bench)?, picture.duration))
}

/// Without size and date a changed file would keep its old thumbnail.
fn is_exact(version: &Version) -> bool {
    version.size.is_some() && (version.mtime_ns.is_some() || version.etag.is_some())
}

impl ThumbJob {
    fn key(&self, version: &Version) -> SurfaceKey {
        let place = self.location.place.0.to_le_bytes();
        SurfaceKey {
            source: SourceKey::new(&place, &self.location, version),
            page: 0,
            stage: SurfaceStage::Thumb(self.bucket),
        }
    }

    /// From the store or from the file, together with the version that it shows.
    pub fn picture(&self, tier: Tier, bench: &Bench) -> Result<(Version, Picture), DecodeError> {
        let listed = match &self.maker {
            Maker::Folder(folder) => folder.version(self),
            _ => self.version.clone(),
        };
        let listed = listed.filter(is_exact);
        if let Some(version) = &listed
            && let Some(picture) = self.stored(version, tier)?
        {
            return Ok((version.clone(), picture));
        }
        let (version, picture) = match &self.maker {
            Maker::Decoder => {
                let most = PREFETCH_INPUT;
                let source = bench
                    .outside
                    .open_thumb(&self.location, most, &self.cancel)?;
                let version = source.version().clone();
                if listed.as_ref() != Some(&version)
                    && let Some(picture) = self.stored(&version, tier)?
                {
                    return Ok((version, picture));
                }
                (version, self.decoded(&source, tier, bench)?)
            }
            Maker::Media(media, kind) => {
                let version = match listed {
                    Some(version) => version,
                    None => {
                        // Reads no more than the start of the file.
                        let source = bench.outside.open(&self.location, u64::MAX, &self.cancel)?;
                        let version = source.version().clone();
                        if let Some(picture) = self.stored(&version, tier)? {
                            return Ok((version, picture));
                        }
                        version
                    }
                };
                let picture = media_thumbs::make(self, &**media, *kind, tier)?;
                (version, picture)
            }
            Maker::Folder(folder) => {
                let version = folder.version(self).unwrap_or_default();
                (version, folder.make(self, tier, bench)?)
            }
        };
        let made = picture.pixels.size().long_edge();
        let is_complete = made >= tier.edge().min(picture.full_size.long_edge());
        if let Some(store) = &self.store
            && is_complete
            && is_exact(&version)
        {
            let mut data = pack_thumb(&picture.pixels);
            media_thumbs::add_length(&mut data, picture.duration);
            let full_size = picture.full_size;
            let stored = StoredThumb { full_size, data };
            store.put(&self.key(&version).source, tier, &stored);
        }
        Ok((version, picture))
    }

    fn decoded(
        &self,
        source: &Arc<dyn ByteSource>,
        tier: Tier,
        bench: &Bench,
    ) -> Result<Picture, DecodeError> {
        let mut limits = Limits::for_thumbnail();
        limits.max_input_bytes = PREFETCH_INPUT;
        let path = self.location.path.to_string_lossy();
        let name = path.rsplit(['/', '\\']).next();
        let ctx = DecodeCtx::new(&self.cancel, &limits);
        let mut opened = fm_decode::open(source, name, &ctx)?;
        let info = opened.reader.info().clone();
        let reader = &mut *opened.reader;
        let thumb = match embedded_thumb(reader, self.bucket.edge(), tier.edge(), &ctx)? {
            Some(thumb) => thumb,
            None => {
                let area = Size::new(2 * tier.edge(), 2 * tier.edge());
                let stage = Stage::Fit(area);
                let needed = output_bytes(&info, scaled(opened.decoder, info.format), stage);
                let needed = needed.min(limits.max_output_bytes);
                let _reserved = bench.budget.reserve(needed, false, &self.cancel)?;
                // The wait for memory does not count against the decoder.
                limits.deadline = Limits::for_thumbnail().deadline;
                let ctx = DecodeCtx::new(&self.cancel, &limits);
                decode_thumb(reader, tier.edge(), &ctx)?
            }
        };
        Ok(Picture {
            pixels: thumb.pixels,
            full_size: thumb.full_size,
            duration: None,
        })
    }

    fn stored(&self, version: &Version, tier: Tier) -> Result<Option<Picture>, DecodeError> {
        let Some(store) = self.store.as_ref().filter(|_| is_exact(version)) else {
            return Ok(None);
        };
        let Some(mut stored) = store.get(&self.key(version).source, tier) else {
            return Ok(None);
        };
        let duration = media_thumbs::split_length(&mut stored.data);
        let limits = Limits::for_thumbnail();
        let ctx = DecodeCtx::new(&self.cancel, &limits);
        match unpack_thumb(stored.data, &ctx) {
            Ok(pixels) => Ok(Some(Picture {
                pixels,
                full_size: stored.full_size,
                duration,
            })),
            Err(DecodeError::Cancelled) => Err(DecodeError::Cancelled),
            // A damaged file is replaced by the new thumbnail.
            Err(_) => Ok(None),
        }
    }

    fn upload(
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
