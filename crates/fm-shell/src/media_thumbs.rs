//! Connects the engine, which orders and stores thumbnails, with the crates that can make a picture
//! of a film.

use std::path::Path;

use fm_core::{Cancel, DecodeError, MediaKind};
use fm_engine::{MediaPicture, MediaThumbs};
use fm_video::{ExtractError, Extractor};

#[derive(Default)]
pub(crate) struct Maker {
    films: Extractor,
}

impl MediaThumbs for Maker {
    fn takes(&self, kind: MediaKind) -> bool {
        kind == MediaKind::Video
    }

    fn make(
        &self,
        file: &Path,
        _: MediaKind,
        edge: u32,
        cancel: &Cancel,
    ) -> Result<MediaPicture, DecodeError> {
        let still = self.films.still(file, edge, cancel);
        let still = still.map_err(|error| match error {
            ExtractError::Cancelled => DecodeError::Cancelled,
            ExtractError::TimedOut => DecodeError::TimedOut,
            error => DecodeError::damaged(error.to_string()),
        })?;
        Ok(MediaPicture {
            pixels: still.pixels,
            orientation: still.orientation,
            full_size: still.full_size,
            duration: still.duration,
        })
    }
}
