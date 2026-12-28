//! Makes one thumbnail on a decode thread: from the store, from the version that the file holds, or
//! from the picture.

use std::sync::Arc;
use std::time::Duration;

use fm_cache::{NewThumb, StoredThumb, ThumbStore, Tier};
use fm_core::trace::{self, Stage as Step};
use fm_core::tune;
use fm_core::{
    Alpha, ByteSource, Cancel, DecodeCtx, DecodeError, Limits, Location, MediaKind, PixelBuf, Size,
    SourceKey, SurfaceKey, SurfaceStage, TextureAlpha, TextureClass, TextureDesc, ThumbBucket,
    UploadError, UploadFormat, Version,
};
use fm_decode::{
    decode_thumb, embedded_thumb, shrink_thumb, thumb_blocks, thumb_pixels, tiny_blocks,
};

use crate::job::{Bench, Gpu, JobId, Stage, output_bytes, scaled};
use crate::policy::THUMB_INPUT;
use crate::thumbs::folder::FolderJob;
use crate::thumbs::net_lane::{self, ServerJob};
use crate::thumbs::stored::{self, StoredDone, StoredFile};
use crate::{FileTrouble, MediaThumbs, ThumbFacts, media_thumbs};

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
    /// A server, or the file when that has none.
    Server(ServerJob),
    /// These, which the store has.
    Stored(Vec<StoredFile>),
    /// The preview in the first bytes of a photo.
    Head,
    /// These files of a folder on a server, for the store only.
    Ahead(Vec<(Location, Version)>),
}

pub(crate) struct ThumbDone {
    pub job: JobId,
    pub outcome: ThumbOutcome,
    /// Of a film.
    pub duration: Option<Duration>,
    pub facts: ThumbFacts,
    /// For [`Maker::Stored`].
    pub more: Vec<StoredDone>,
}

pub(crate) enum ThumbOutcome {
    /// On the device with this generation.
    Ready(SurfaceKey, u32),
    NoRoom,
    /// The first bytes have none, so the file has to be decoded.
    NoPreview,
    Cancelled,
    Failed,
}

/// Made from the file, with the long edge of a tier, unless the file has no more.
pub(crate) struct Picture {
    pub pixels: Arc<PixelBuf>,
    pub full_size: Size,
    pub duration: Option<Duration>,
}

enum Found {
    Stored(StoredThumb),
    Made(Picture),
}

/// One tier in blocks, as the GPU and the store take it.
pub(crate) struct Level {
    tier: Tier,
    size: Size,
    blocks: Vec<u8>,
}

/// Bytes at the start of a photo that hold its EXIF data, its size and the preview.
const HEAD: usize = 128 << 10;

/// Linear light in sRGB to linear Rec.2020, column by column.
pub(super) const SRGB_TO_WORKING: [[f32; 3]; 3] = [
    [0.6274039, 0.0690973, 0.0163914],
    [0.329283, 0.9195404, 0.0880133],
    [0.0433131, 0.0113623, 0.8955953],
];

pub(crate) fn run(job: &ThumbJob, bench: &Bench) -> ThumbDone {
    if trace::is_on() {
        trace::set_subject(Some(job.location.path.to_string_lossy().into()));
    }
    if let Maker::Stored(files) = &job.maker {
        return stored::run(job, files);
    }
    let mut span = trace::span(Step::Thumb);
    let mut facts = ThumbFacts::default();
    let (outcome, duration) = make(job, bench, &mut facts).unwrap_or_else(|error| match error {
        DecodeError::Cancelled => {
            span.fail(&"cancelled");
            (ThumbOutcome::Cancelled, None)
        }
        error => {
            span.fail(&error);
            tracing::debug!(%error, location = ?job.location, "no thumbnail");
            facts.trouble = job.trouble(&error);
            (ThumbOutcome::Failed, None)
        }
    });
    if matches!(outcome, ThumbOutcome::NoPreview) {
        // Nothing was made, and the photo itself comes next.
        span.fail(&"cancelled");
    }
    ThumbDone {
        job: job.id,
        outcome,
        duration,
        facts,
        more: Vec::new(),
    }
}

fn make(
    job: &ThumbJob,
    bench: &Bench,
    facts: &mut ThumbFacts,
) -> Result<(ThumbOutcome, Option<Duration>), DecodeError> {
    if let Maker::Ahead(files) = &job.maker {
        net_lane::run_ahead(job, files, bench)?;
        // Nothing for the screen yet.
        return Ok((ThumbOutcome::Cancelled, None));
    }
    if matches!(job.maker, Maker::Head) {
        return Ok((job.head(bench)?, None));
    }
    let ready = |key| ThumbOutcome::Ready(key, job.gpu.generation);
    // The length of a film is in the store, not on the GPU.
    if matches!(job.maker, Maker::Decoder)
        && let Some(version) = &job.version
        && is_exact(version)
        && job.gpu.uploader.resident(&job.key(version))
    {
        return Ok((ready(job.key(version)), None));
    }
    let tier = Tier::of(job.bucket);
    let (version, found) = job.find(tier, bench)?;
    let mut key = job.key(&version);
    let mut shown = tier;
    if let (Maker::Server(_), Found::Made(picture)) = (&job.maker, &found)
        && picture.pixels.size().long_edge() < job.bucket.edge().min(picture.full_size.long_edge())
    {
        // A preview that is too small for the cell. The next job makes a better one.
        key.stage = SurfaceStage::Thumb(ThumbBucket::Px160);
        shown = Tier::Px160;
    }
    facts.full_size = Some(match &found {
        Found::Stored(stored) => as_shown(stored.full_size, stored.size),
        Found::Made(picture) => as_shown(picture.full_size, picture.pixels.size()),
    });
    let is_there = job.gpu.uploader.resident(&key);
    match found {
        Found::Stored(stored) => {
            let outcome = if is_there {
                ready(key)
            } else {
                job.upload(key, stored.size, stored.has_alpha, &stored.blocks)?
            };
            Ok((outcome, stored.duration))
        }
        Found::Made(picture) => {
            let level = job.level(&picture, shown, &job.cancel)?;
            let has_alpha = picture.pixels.alpha == Alpha::Straight;
            let outcome = if is_there {
                ready(key)
            } else {
                job.upload(key, level.size, has_alpha, &level.blocks)?
            };
            // It is on its way to the screen, and nobody waits for the rest.
            job.store(&version, &picture, Some(level));
            Ok((outcome, picture.duration))
        }
    }
}

/// Some decoders tell the size before the turn. The thumbnail is turned already.
pub(super) fn as_shown(full: Size, thumb: Size) -> Size {
    let is_other = full.width > full.height && thumb.width < thumb.height
        || full.width < full.height && thumb.width > thumb.height;
    if is_other {
        Size::new(full.height, full.width)
    } else {
        full
    }
}

/// Without size and date a changed file would keep its old thumbnail.
pub(super) fn is_exact(version: &Version) -> bool {
    version.size.is_some() && (version.mtime_ns.is_some() || version.etag.is_some())
}

/// Names the texture of a thumbnail.
pub(super) fn thumb_key(file: &Location, version: &Version, bucket: ThumbBucket) -> SurfaceKey {
    let place = file.place.0.to_le_bytes();
    SurfaceKey {
        source: SourceKey::new(&place, file, version),
        page: 0,
        stage: SurfaceStage::Thumb(bucket),
    }
}

pub(super) fn thumb_desc(key: SurfaceKey, size: Size, has_alpha: bool) -> TextureDesc {
    TextureDesc {
        key,
        size,
        format: UploadFormat::Bc7Srgb,
        alpha: if has_alpha {
            TextureAlpha::Premultiplied
        } else {
            TextureAlpha::Opaque
        },
        to_working: SRGB_TO_WORKING,
        mips: false,
        class: TextureClass::Thumb,
    }
}

pub(super) fn is_jpeg(name: Option<&str>) -> bool {
    let extension = name.and_then(|name| Some(name.rsplit_once('.')?.1));
    extension.is_some_and(|e| e.eq_ignore_ascii_case("jpg") || e.eq_ignore_ascii_case("jpeg"))
}

impl ThumbJob {
    /// Whether the file is to blame. A folder without pictures and a song without a cover are not
    /// damaged.
    fn trouble(&self, error: &DecodeError) -> Option<FileTrouble> {
        if !matches!(
            self.maker,
            Maker::Decoder | Maker::Media(_, MediaKind::Video)
        ) {
            return None;
        }
        match error {
            DecodeError::Damaged { .. } | DecodeError::Crashed => Some(FileTrouble::Damaged),
            DecodeError::Unsupported { .. } => Some(FileTrouble::Unsupported),
            _ => None,
        }
    }

    fn key(&self, version: &Version) -> SurfaceKey {
        thumb_key(&self.location, version, self.bucket)
    }

    /// Makes the wanted size for the store, when that does not have it. `false` when it does.
    pub fn prepare(&self, bench: &Bench) -> Result<bool, DecodeError> {
        let tier = Tier::of(self.bucket);
        if matches!(self.maker, Maker::Decoder) && self.prepare_from_head(tier, bench)? {
            return Ok(true);
        }
        let (version, found) = self.find_as(tier, tier, bench)?;
        let Found::Made(picture) = found else {
            return Ok(false);
        };
        self.store(&version, &picture, None);
        Ok(true)
    }

    /// The preview of a camera is enough for small cells, and costs a few kilobytes of the file.
    fn prepare_from_head(&self, tier: Tier, bench: &Bench) -> Result<bool, DecodeError> {
        let path = self.location.path.to_string_lossy();
        let name = path.rsplit(['/', '\\']).next();
        let size = self.version.as_ref().and_then(|version| version.size);
        if tune::EXACT_THUMBS.is_on()
            || tier != Tier::Px160
            || !is_jpeg(name)
            || size.is_none_or(|size| size < net_lane::SMALL_JPEG)
        {
            return Ok(false);
        }
        let head = bench.outside.head(&self.location, HEAD, &self.cancel)?;
        let Some(picture) = net_lane::preview_in(self, &head, name, tier)? else {
            return Ok(false);
        };
        let made = picture.pixels.size().long_edge();
        let is_sharp = made >= tier.edge().min(picture.full_size.long_edge());
        if is_sharp {
            self.store(head.version(), &picture, None);
        }
        Ok(is_sharp)
    }

    /// The pixels from the store or from the file, together with the version that they show. For a
    /// picture that is made of several.
    pub fn picture(&self, tier: Tier, bench: &Bench) -> Result<(Version, Picture), DecodeError> {
        let (version, found) = self.find(tier, bench)?;
        let picture = match found {
            Found::Made(picture) => {
                self.store(&version, &picture, None);
                picture
            }
            Found::Stored(stored) => Picture {
                pixels: Arc::new(thumb_pixels(&stored.blocks, stored.size, stored.has_alpha)?),
                full_size: stored.full_size,
                duration: stored.duration,
            },
        };
        Ok((version, picture))
    }

    /// Reads no more than the start of a photo that was never seen.
    fn head(&self, bench: &Bench) -> Result<ThumbOutcome, DecodeError> {
        let tier = Tier::of(self.bucket);
        let upload = |version: &Version, stored: &StoredThumb| {
            let key = self.key(version);
            self.upload(key, stored.size, stored.has_alpha, &stored.blocks)
        };
        let listed = self.version.as_ref().filter(|version| is_exact(version));
        if let Some(version) = listed
            && let Some(stored) = self.stored(version, tier)
        {
            return upload(version, &stored);
        }
        let head = bench.outside.head(&self.location, HEAD, &self.cancel)?;
        let version = head.version().clone();
        if listed != Some(&version)
            && let Some(stored) = self.stored(&version, tier)
        {
            return upload(&version, &stored);
        }
        let path = self.location.path.to_string_lossy();
        let name = path.rsplit(['/', '\\']).next();
        let Some(picture) = net_lane::preview_in(self, &head, name, tier)? else {
            return Ok(ThumbOutcome::NoPreview);
        };
        let made = picture.pixels.size().long_edge();
        let is_sharp = made >= self.bucket.edge().min(picture.full_size.long_edge());
        let mut key = self.key(&version);
        let tier = if is_sharp { tier } else { Tier::Px160 };
        if !is_sharp {
            key.stage = SurfaceStage::Thumb(ThumbBucket::Px160);
        }
        let level = self.level(&picture, tier, &self.cancel)?;
        let has_alpha = picture.pixels.alpha == Alpha::Straight;
        let outcome = self.upload(key, level.size, has_alpha, &level.blocks)?;
        // The picture itself follows and has more.
        if is_sharp {
            self.store(&version, &picture, Some(level));
        }
        Ok(outcome)
    }

    fn find(&self, tier: Tier, bench: &Bench) -> Result<(Version, Found), DecodeError> {
        // One decode is enough for both of the small tiers.
        let source_tier = match tier {
            Tier::Px160 => Tier::Px320,
            other => other,
        };
        self.find_as(tier, source_tier, bench)
    }

    /// `tier` from the store, or a picture with the size of `source_tier` from the file.
    fn find_as(
        &self,
        tier: Tier,
        source_tier: Tier,
        bench: &Bench,
    ) -> Result<(Version, Found), DecodeError> {
        let listed = match &self.maker {
            Maker::Folder(folder) => folder.version(self),
            Maker::Server(server) => server.version(self),
            _ => self.version.clone(),
        };
        let listed = listed.filter(is_exact);
        if let Some(version) = &listed
            && let Some(stored) = self.stored(version, tier)
        {
            return Ok((version.clone(), Found::Stored(stored)));
        }
        if let Some(version) = &listed
            && let Some(store) = self.store.as_ref().filter(|_| self.may_have_nothing())
            && store.has_nothing(&self.location, version)
        {
            return Err(DecodeError::NoPicture);
        }
        let (version, picture) = match &self.maker {
            Maker::Decoder => {
                let most = THUMB_INPUT;
                let source = bench.outside.open(&self.location, most, &self.cancel)?;
                let version = source.version().clone();
                if listed.as_ref() != Some(&version)
                    && let Some(stored) = self.stored(&version, tier)
                {
                    return Ok((version, Found::Stored(stored)));
                }
                let path = self.location.path.to_string_lossy();
                let name = path.rsplit(['/', '\\']).next();
                let picture = self.decoded(&source, name, most, source_tier, bench)?;
                (version, picture)
            }
            Maker::Media(media, kind) => {
                let version = match listed {
                    Some(version) => version,
                    None => {
                        // Reads no more than the start of the file.
                        let source = bench.outside.open(&self.location, u64::MAX, &self.cancel)?;
                        let version = source.version().clone();
                        if let Some(stored) = self.stored(&version, tier) {
                            return Ok((version, Found::Stored(stored)));
                        }
                        version
                    }
                };
                let made = media_thumbs::make(self, &**media, *kind, source_tier);
                let picture = self.or_nothing(&version, made)?;
                (version, picture)
            }
            Maker::Folder(folder) => {
                let version = folder.version(self).unwrap_or_default();
                let made = folder.make(self, source_tier, bench);
                let picture = self.or_nothing(&version, made)?;
                (version, picture)
            }
            Maker::Server(server) => {
                let version = listed.unwrap_or_default();
                (version, server.make(self, source_tier, bench)?)
            }
            Maker::Ahead(_) | Maker::Stored(_) | Maker::Head => {
                return Err(DecodeError::damaged("nothing to decode"));
            }
        };
        Ok((version, Found::Made(picture)))
    }

    /// Songs without a cover and folders without pictures.
    fn may_have_nothing(&self) -> bool {
        matches!(
            self.maker,
            Maker::Media(_, MediaKind::Audio) | Maker::Folder(_)
        )
    }

    /// Keeps that there is nothing, so the next start does not look again.
    fn or_nothing(
        &self,
        version: &Version,
        made: Result<Picture, DecodeError>,
    ) -> Result<Picture, DecodeError> {
        if matches!(made, Err(DecodeError::NoPicture))
            && self.may_have_nothing()
            && is_exact(version)
            && let Some(store) = &self.store
        {
            store.put_nothing(&self.location, version);
        }
        made
    }

    pub fn stored(&self, version: &Version, tier: Tier) -> Option<StoredThumb> {
        let store = self.store.as_ref().filter(|_| is_exact(version))?;
        let _span = trace::span(Step::StoreRead);
        store.get(&self.location, version, tier)
    }

    fn level(&self, picture: &Picture, tier: Tier, cancel: &Cancel) -> Result<Level, DecodeError> {
        let limits = Limits::for_thumbnail();
        let ctx = DecodeCtx::new(cancel, &limits);
        let pixels = shrink_thumb(&picture.pixels, tier.edge(), &ctx)?;
        let _span = trace::span(Step::Pack);
        Ok(Level {
            tier,
            size: pixels.size(),
            blocks: thumb_blocks(&pixels, cancel)?,
        })
    }

    /// Keeps every tier for which the picture has enough pixels. `ready` is one of them.
    pub fn store(&self, version: &Version, picture: &Picture, ready: Option<Level>) {
        let Some(store) = self.store.as_ref().filter(|_| is_exact(version)) else {
            return;
        };
        let made = picture.pixels.size().long_edge();
        let full = picture.full_size.long_edge();
        // The work is nearly done, so the end of the job does not stop it.
        let cancel = Cancel::new();
        let mut levels: Vec<Level> = ready.into_iter().collect();
        for tier in Tier::ALL {
            let is_there = levels.iter().any(|level| level.tier == tier);
            // A small picture has the same pixels in all tiers above it.
            let is_enough = made >= tier.edge() || made >= full && tier != Tier::Px640;
            if is_enough && !is_there {
                match self.level(picture, tier, &cancel) {
                    Ok(level) => levels.push(level),
                    Err(error) => tracing::debug!(%error, "a tier is left out"),
                }
            }
        }
        levels.retain(|level| made >= level.tier.edge().min(full));
        let limits = Limits::for_thumbnail();
        let tiny = tiny_blocks(&picture.pixels, &DecodeCtx::new(&cancel, &limits));
        let (Ok(tiny), false) = (tiny, levels.is_empty()) else {
            return;
        };
        let levels: Vec<_> = levels
            .iter()
            .map(|level| (level.tier, level.size, &*level.blocks))
            .collect();
        let thumb = NewThumb {
            full_size: picture.full_size,
            duration: picture.duration,
            has_alpha: picture.pixels.alpha == Alpha::Straight,
            average: tiny.average,
            tiny: &tiny.blocks,
            levels: &levels,
        };
        let _span = trace::span(Step::StoreWrite);
        store.put(&self.location, version, &thumb);
    }

    /// Reads at most `most_input` bytes at once.
    pub fn decoded(
        &self,
        source: &Arc<dyn ByteSource>,
        name: Option<&str>,
        most_input: u64,
        tier: Tier,
        bench: &Bench,
    ) -> Result<Picture, DecodeError> {
        let mut limits = Limits::for_thumbnail();
        limits.max_input_bytes = most_input;
        let ctx = DecodeCtx::new(&self.cancel, &limits);
        let reading = trace::span(Step::Header);
        let mut opened = fm_decode::open(source, name, &ctx)?;
        drop(reading);
        let info = opened.reader.info().clone();
        let reader = &mut *opened.reader;
        let thumb = match embedded_thumb(reader, self.bucket.edge(), tier.edge(), &ctx)? {
            Some(thumb) => thumb,
            None => {
                let area = Size::new(2 * tier.edge(), 2 * tier.edge());
                let stage = Stage::Fit(area);
                let is_scaled = scaled(opened.decoder, info.format);
                let mut needed = output_bytes(&info, is_scaled, stage);
                if !is_scaled {
                    // The picture and what the decoder keeps beside it.
                    needed = needed.saturating_mul(2);
                }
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

    fn upload(
        &self,
        key: SurfaceKey,
        size: Size,
        has_alpha: bool,
        blocks: &[u8],
    ) -> Result<ThumbOutcome, DecodeError> {
        let _span = trace::span(Step::Upload);
        if self.gpu.uploader.resident(&key) {
            return Ok(ThumbOutcome::Ready(key, self.gpu.generation));
        }
        let desc = thumb_desc(key, size, has_alpha);
        let uploaded = self.gpu.uploader.begin(&desc).and_then(|mut lease| {
            lease.write(0, blocks, &self.cancel)?;
            lease.finish()
        });
        match uploaded {
            Ok(()) => Ok(ThumbOutcome::Ready(key, self.gpu.generation)),
            Err(UploadError::Cancelled) => Err(DecodeError::Cancelled),
            Err(error) => {
                tracing::debug!(%error, "no room for a thumbnail");
                Ok(ThumbOutcome::NoRoom)
            }
        }
    }
}
