//! Picks who makes the still of a film: FFmpeg, and libmpv for what FFmpeg cannot do.

use std::path::Path;

use fm_core::{Cancel, MediaKind};

use crate::extract::{ExtractError, Extractor, Still};
use crate::extract_ffmpeg::{FilmError, film_still};

/// Makes stills of films and covers of songs. Can be asked by any number of threads.
#[derive(Default)]
pub struct Films {
    mpv: Extractor,
}

impl Films {
    /// A picture with a long edge of `edge`, or smaller for a small film. Blocks, and returns soon
    /// after `cancel`.
    pub fn still(&self, file: &Path, edge: u32, cancel: &Cancel) -> Result<Still, ExtractError> {
        match film_still(file, edge, cancel) {
            Ok(made) => {
                let times = made.times;
                tracing::debug!(?times, codec = made.codec, file = %file.display(), "a still");
                Ok(made.still)
            }
            Err(FilmError::Cancelled) => Err(ExtractError::Cancelled),
            // mpv would not be faster, and it finds no other covers.
            Err(error @ FilmError::TimedOut) => Err(ExtractError::Failed(error.to_string())),
            Err(FilmError::NoPicture) if is_song(file) => Err(ExtractError::NoPicture),
            Err(error) => {
                tracing::debug!(%error, file = %file.display(), "mpv makes a still");
                self.mpv.still(file, edge, cancel)
            }
        }
    }
}

fn is_song(file: &Path) -> bool {
    MediaKind::from_name(&file.to_string_lossy()) == MediaKind::Audio
}
