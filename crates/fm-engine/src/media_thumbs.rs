//! Thumbnails of files that are not pictures. The engine has no GPU crate below it and knows no
//! film library, so the program gives it a [`MediaThumbs`]. Order, cancelling and the store are the
//! same as for pictures.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use fm_cache::Tier;
use fm_core::{Cancel, DecodeCtx, DecodeError, Limits, MediaKind, Orientation, PixelBuf, Size};
use fm_decode::{shrink_thumb, turned};

use crate::thumbs::{Picture, ThumbJob};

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

pub(crate) fn make(
    job: &ThumbJob,
    media: &dyn MediaThumbs,
    kind: MediaKind,
    tier: Tier,
) -> Result<Picture, DecodeError> {
    let Some(path) = job.location.path.as_local() else {
        return Err(DecodeError::damaged("not on a local disk"));
    };
    let made = media.make(path, kind, tier.edge(), &job.cancel)?;
    let pixels = Arc::new(turned(made.pixels, made.orientation)?);
    let limits = Limits::for_thumbnail();
    let ctx = DecodeCtx::new(&job.cancel, &limits);
    Ok(Picture {
        pixels: shrink_thumb(&pixels, tier.edge(), &ctx)?,
        full_size: made.full_size,
        duration: made.duration,
    })
}

pub(crate) fn add_length(data: &mut Vec<u8>, duration: Option<Duration>) {
    if let Some(duration) = duration {
        data.extend(LENGTH);
        data.extend((duration.as_millis() as u64).to_le_bytes());
    }
}

/// Leaves only the picture in `data`.
pub(crate) fn split_length(data: &mut Vec<u8>) -> Option<Duration> {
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
