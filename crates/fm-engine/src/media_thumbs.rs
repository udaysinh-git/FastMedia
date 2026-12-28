//! Thumbnails of files that are not pictures. The engine has no GPU crate below it and knows no
//! film library, so the program gives it a [`MediaThumbs`]. Order, cancelling and the store are the
//! same as for pictures.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use fm_cache::{StoredThumb, Tier};
use fm_core::{
    Cancel, DecodeCtx, DecodeError, Limits, MediaKind, Orientation, PixelBuf, Size, ThumbBucket,
    Version,
};
use fm_decode::{pack_thumb, shrink_thumb, turned, unpack_thumb};

use crate::job::Bench;
use crate::thumbs::{ThumbJob, ThumbOutcome, is_exact};

/// Follows the picture in the store, with the length of the film in milliseconds. A picture without
/// it has no length.
const LENGTH: [u8; 4] = *b"FMLN";

/// Makes one picture of a film. Called on the decode threads, for a few files at a time.
pub trait MediaThumbs: Send + Sync {
    fn takes(&self, kind: MediaKind) -> bool;

    /// A picture with a long edge of about `edge`. May block, but has to return soon after `cancel`.
    fn make(
        &self,
        file: &Path,
        kind: MediaKind,
        edge: u32,
        cancel: &Cancel,
    ) -> Result<MediaPicture, DecodeError>;
}

pub struct MediaPicture {
    /// `Rgba8` in sRGB, before the turn.
    pub pixels: PixelBuf,
    pub orientation: Orientation,
    /// Displayed size of the film itself, after the turn.
    pub full_size: Size,
    pub duration: Option<Duration>,
}

type Made = (ThumbOutcome, Option<Duration>);

pub(crate) fn make(
    job: &ThumbJob,
    media: &dyn MediaThumbs,
    kind: MediaKind,
    bench: &Bench,
) -> Result<Made, DecodeError> {
    let version = match &job.version {
        Some(version) if is_exact(version) => version.clone(),
        // Reads no more than the start of the file.
        _ => {
            let source = bench.outside.open(&job.location, u64::MAX, &job.cancel)?;
            source.version().clone()
        }
    };
    let tier = Tier::of(job.bucket);
    if let Some(made) = stored(job, &version, tier, bench)? {
        return Ok(made);
    }
    let Some(path) = job.location.path.as_local() else {
        return Err(DecodeError::damaged("not on a local disk"));
    };
    let picture = media.make(path, kind, tier.edge(), &job.cancel)?;
    let pixels = Arc::new(turned(picture.pixels, picture.orientation)?);
    let limits = Limits::for_thumbnail();
    let ctx = DecodeCtx::new(&job.cancel, &limits);
    let pixels = shrink_thumb(&pixels, tier.edge(), &ctx)?;
    let small = shrink_thumb(&pixels, job.bucket.edge(), &ctx)?;
    let outcome = job.upload(job.key(&version), &small, bench)?;
    if let Some(store) = &job.store
        && is_exact(&version)
    {
        let mut data = pack_thumb(&pixels);
        if let Some(duration) = picture.duration {
            data.extend(LENGTH);
            data.extend((duration.as_millis() as u64).to_le_bytes());
        }
        let full_size = picture.full_size;
        let thumb = StoredThumb { full_size, data };
        store.put(&job.key(&version).source, tier, &thumb);
    }
    Ok((outcome, picture.duration))
}

fn stored(
    job: &ThumbJob,
    version: &Version,
    tier: Tier,
    bench: &Bench,
) -> Result<Option<Made>, DecodeError> {
    let key = job.key(version);
    let Some(store) = job.store.as_ref().filter(|_| is_exact(version)) else {
        return Ok(None);
    };
    let Some(mut stored) = store.get(&key.source, tier) else {
        return Ok(None);
    };
    let duration = split_length(&mut stored.data);
    if job.gpu.uploader.resident(&key) {
        let ready = ThumbOutcome::Ready(key, job.gpu.generation);
        return Ok(Some((ready, duration)));
    }
    match unpacked(stored.data, job.bucket, &job.cancel) {
        Ok(pixels) => Ok(Some((job.upload(key, &pixels, bench)?, duration))),
        Err(DecodeError::Cancelled) => Err(DecodeError::Cancelled),
        // A damaged file is replaced by the new thumbnail.
        Err(_) => Ok(None),
    }
}

fn unpacked(
    data: Vec<u8>,
    bucket: ThumbBucket,
    cancel: &Cancel,
) -> Result<Arc<PixelBuf>, DecodeError> {
    let limits = Limits::for_thumbnail();
    let ctx = DecodeCtx::new(cancel, &limits);
    shrink_thumb(&unpack_thumb(data, &ctx)?, bucket.edge(), &ctx)
}

/// Leaves only the picture in `data`.
fn split_length(data: &mut Vec<u8>) -> Option<Duration> {
    let (rest, millis) = data.split_last_chunk::<8>()?;
    let (rest, mark) = rest.split_last_chunk::<4>()?;
    if *mark != LENGTH {
        return None;
    }
    let (picture, duration) = (
        rest.len(),
        Duration::from_millis(u64::from_le_bytes(*millis)),
    );
    data.truncate(picture);
    Some(duration)
}
