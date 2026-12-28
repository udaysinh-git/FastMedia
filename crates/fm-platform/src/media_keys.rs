//! Media keys and the media panel of the system. Windows, macOS and Linux send the keys to the
//! program that has told them last what it plays, whichever window has the focus.

use std::io;
use std::time::{Duration, Instant};

use winit::window::Window;

use crate::EventSink;

#[cfg_attr(windows, path = "media_keys/windows.rs")]
#[cfg_attr(target_os = "macos", path = "media_keys/macos.rs")]
#[cfg_attr(target_os = "linux", path = "media_keys/linux.rs")]
mod system;

/// The panel counts the time by itself. It is told again when it is wrong by more than this.
const DRIFT: Duration = Duration::from_millis(1500);

/// What the user asks for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MediaKey {
    Play,
    Pause,
    Toggle,
    Stop,
    Next,
    Previous,
    /// In seconds, negative for back.
    SeekBy(f64),
    SeekTo(Duration),
}

/// What the panel shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NowPlaying {
    pub title: String,
    pub artist: String,
    pub album: String,
    /// A song and not a film.
    pub is_sound: bool,
    pub is_playing: bool,
    pub position: Duration,
    /// `None` for a live stream.
    pub length: Option<Duration>,
    pub speed: f64,
}

/// A small picture for the panel. Made on any thread, which can take a moment.
pub struct Cover(system::Cover);

impl Cover {
    /// From a PNG file.
    pub fn new(png: Vec<u8>) -> io::Result<Self> {
        system::Cover::new(png).map(Self)
    }
}

/// The entry of this program in the panel. The keys arrive as `PlatformEvent::MediaKey`. Dropping
/// it takes the entry away.
pub struct MediaPanel {
    panel: system::Panel,
    told: Option<(NowPlaying, Instant)>,
}

impl MediaPanel {
    /// Lives on the thread of the event loop, like the window.
    pub fn new(window: &Window, sink: &EventSink) -> io::Result<Self> {
        let panel = system::Panel::new(window, sink.clone())?;
        Ok(Self { panel, told: None })
    }

    /// Cheap when nothing has changed but the time.
    pub fn show(&mut self, now: &NowPlaying) {
        let time = Instant::now();
        if let Some((told, at)) = &self.told
            && is_expected(told, now, time.saturating_duration_since(*at))
        {
            return;
        }
        let is_same_file = self.told.as_ref().is_some_and(|(told, _)| {
            (&told.title, &told.artist, &told.album) == (&now.title, &now.artist, &now.album)
                && told.is_sound == now.is_sound
        });
        if let Err(error) = self.panel.show(now, !is_same_file) {
            tracing::warn!(%error, "the media panel shows nothing");
        }
        self.told = Some((now.clone(), time));
    }

    /// `None` for a file without a picture.
    pub fn set_cover(&mut self, cover: Option<Cover>) {
        if let Err(error) = self.panel.set_cover(cover.map(|cover| cover.0)) {
            tracing::warn!(%error, "the media panel shows no cover");
        }
    }
}

/// Whether the panel shows `now` already, some time after it was told `told`.
fn is_expected(told: &NowPlaying, now: &NowPlaying, since: Duration) -> bool {
    let position = if told.is_playing {
        told.position + since.mul_f64(told.speed.clamp(0.0, 100.0))
    } else {
        told.position
    };
    let same = NowPlaying {
        position: now.position,
        ..told.clone()
    };
    same == *now && position.abs_diff(now.position) < DRIFT
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_panel_is_told_about_jumps_and_not_about_time() {
        let at = |seconds: f64| NowPlaying {
            is_playing: true,
            position: Duration::from_secs_f64(seconds),
            speed: 2.0,
            ..NowPlaying::default()
        };
        let later = Duration::from_secs(5);
        assert!(is_expected(&at(10.0), &at(20.5), later));
        assert!(!is_expected(&at(10.0), &at(60.0), later));
        assert!(!is_expected(&at(10.0), &at(15.0), later));
        let paused = NowPlaying {
            is_playing: false,
            ..at(20.0)
        };
        assert!(!is_expected(&at(10.0), &paused, later));
        assert!(is_expected(&paused, &paused, later));
    }
}
