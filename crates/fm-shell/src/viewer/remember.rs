//! What the viewer keeps of a file that is left, and of the choices of the user. Batch 2 keeps it
//! over restarts.

use super::ViewerState;

#[cfg(feature = "video")]
pub(super) use films::{Places, opened};

/// Before a window closes, also at the end of the program.
pub(crate) fn closing(viewer: &mut ViewerState) {
    #[cfg(feature = "video")]
    viewer.film.remember();
    #[cfg(not(feature = "video"))]
    let _ = viewer;
}

#[cfg(feature = "video")]
mod films {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use fm_core::MediaKind;
    use fm_video::{Playback, Player, Stage};

    /// A film goes on where it was left when it was watched for longer than this, and not to its end.
    const WORTH_RESUMING: Duration = Duration::from_secs(60);
    const NEARLY_OVER: f64 = 0.95;

    /// Where files were left, until the window closes. One of a server has its address in place of
    /// the path.
    #[derive(Default)]
    pub(in crate::viewer) struct Places(HashMap<PathBuf, Duration>);

    impl Places {
        /// Where the file goes on.
        pub fn start(&self, file: &Path) -> Option<Duration> {
            self.0.get(file).copied()
        }

        /// Notes where the file is left.
        pub fn note(&mut self, file: &Path, now: &Playback) {
            let Some(length) = now.duration.filter(|_| now.stage == Stage::Ready) else {
                return;
            };
            if now.position > WORTH_RESUMING && now.position < length.mul_f64(NEARLY_OVER) {
                self.0.insert(file.to_owned(), now.position);
            } else {
                self.0.remove(file);
            }
        }
    }

    /// Right after the player was told to open a file. An order given here, for instance to pause
    /// or for the speed of the last time, counts from its first frame on.
    pub(in crate::viewer) fn opened(_player: &Player, _file: &Path, _kind: MediaKind) {}
}
