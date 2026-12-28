//! Picks who makes the still of a film: FFmpeg, and libmpv for what FFmpeg cannot do.

use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use fm_core::trace::{self, Stage};
use fm_core::{ByteSource, Cancel, MediaKind};

use crate::extract::{ExtractError, Extractor, Still};
use crate::extract_ffmpeg::{FilmError, FilmStill, StillTimes, film_still, film_still_from};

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
        let is_song = MediaKind::from_name(&file.to_string_lossy()) == MediaKind::Audio;
        let made = film_still(file, edge, cancel);
        let mpv = || self.mpv.still(file, edge, cancel);
        let (still, times) = self.choose(made, is_song, cancel, mpv)?;
        trace::add(Stage::FilmOpen, times.open);
        trace::add(Stage::FilmSeek, times.seek);
        trace::add(Stage::FilmDecode, times.decode);
        trace::add(Stage::FilmScale, times.scale);
        Ok(still)
    }

    /// The same for a file that has no path.
    pub fn still_from(
        &self,
        source: Arc<dyn ByteSource>,
        extension: &str,
        is_song: bool,
        edge: u32,
        cancel: &Cancel,
    ) -> Result<(Still, StillTimes), ExtractError> {
        let kind = if is_song {
            MediaKind::Audio
        } else {
            MediaKind::Video
        };
        let made = film_still_from(&*source, extension, kind, edge, cancel);
        let mpv = || {
            self.mpv
                .still_from(source, extension, is_song, edge, cancel)
        };
        self.choose(made, is_song, cancel, mpv)
    }

    fn choose(
        &self,
        made: Result<FilmStill, FilmError>,
        is_song: bool,
        cancel: &Cancel,
        mpv: impl FnOnce() -> Result<Still, ExtractError>,
    ) -> Result<(Still, StillTimes), ExtractError> {
        match made {
            Ok(made) => {
                tracing::debug!(times = ?made.times, codec = made.codec, "a still");
                Ok((made.still, made.times))
            }
            Err(FilmError::Cancelled) => Err(ExtractError::Cancelled),
            // mpv would not be faster, and it finds no other covers.
            Err(error @ FilmError::TimedOut) => Err(ExtractError::Failed(error.to_string())),
            Err(FilmError::NoPicture) if is_song => Err(ExtractError::NoPicture),
            Err(error) => {
                tracing::debug!(%error, "mpv makes a still");
                Ok((self.by_mpv(cancel, mpv)?, StillTimes::default()))
            }
        }
    }

    fn by_mpv(
        &self,
        cancel: &Cancel,
        mpv: impl FnOnce() -> Result<Still, ExtractError>,
    ) -> Result<Still, ExtractError> {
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
        let still = mpv();
        *self.busy.lock().unwrap_or_else(PoisonError::into_inner) -= 1;
        self.changed.notify_one();
        still
    }
}
