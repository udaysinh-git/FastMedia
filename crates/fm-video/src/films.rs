//! Picks who makes the still of a film: FFmpeg, and libmpv for what FFmpeg cannot do.

use std::path::Path;
use std::sync::{Condvar, Mutex, PoisonError};
use std::time::Duration;

use fm_core::trace::{self, Stage};
use fm_core::{Cancel, MediaKind};

use crate::extract::{ExtractError, Extractor, Still};
use crate::extract_ffmpeg::{FilmError, film_still};

/// Each instance of mpv has threads and memory of its own, so more of them make nothing faster.
const MOST_MPV: usize = 2;
/// Between two looks at `Cancel` while others are at work.
const TICK: Duration = Duration::from_millis(10);

/// Makes stills of films and covers of songs. Can be asked by any number of threads.
#[derive(Default)]
pub struct Films {
    mpv: Extractor,
    /// How many threads use mpv.
    busy: Mutex<usize>,
    changed: Condvar,
}

impl Films {
    /// A picture with a long edge of `edge`, or smaller for a small film. Blocks, and returns soon
    /// after `cancel`.
    pub fn still(&self, file: &Path, edge: u32, cancel: &Cancel) -> Result<Still, ExtractError> {
        match film_still(file, edge, cancel) {
            Ok(made) => {
                let times = made.times;
                trace::add(Stage::FilmOpen, times.open);
                trace::add(Stage::FilmSeek, times.seek);
                trace::add(Stage::FilmDecode, times.decode);
                trace::add(Stage::FilmScale, times.scale);
                tracing::debug!(?times, codec = made.codec, file = %file.display(), "a still");
                Ok(made.still)
            }
            Err(FilmError::Cancelled) => Err(ExtractError::Cancelled),
            // mpv would not be faster, and it finds no other covers.
            Err(error @ FilmError::TimedOut) => Err(ExtractError::Failed(error.to_string())),
            Err(FilmError::NoPicture) if is_song(file) => Err(ExtractError::NoPicture),
            Err(error) => {
                tracing::debug!(%error, file = %file.display(), "mpv makes a still");
                self.by_mpv(file, edge, cancel)
            }
        }
    }

    fn by_mpv(&self, file: &Path, edge: u32, cancel: &Cancel) -> Result<Still, ExtractError> {
        let mut busy = self.busy.lock().unwrap_or_else(PoisonError::into_inner);
        while *busy >= MOST_MPV {
            if cancel.is_cancelled() {
                return Err(ExtractError::Cancelled);
            }
            let waited = self.changed.wait_timeout(busy, TICK);
            busy = waited.unwrap_or_else(PoisonError::into_inner).0;
        }
        *busy += 1;
        drop(busy);
        let still = self.mpv.still(file, edge, cancel);
        *self.busy.lock().unwrap_or_else(PoisonError::into_inner) -= 1;
        self.changed.notify_one();
        still
    }
}

fn is_song(file: &Path) -> bool {
    MediaKind::from_name(&file.to_string_lossy()) == MediaKind::Audio
}
