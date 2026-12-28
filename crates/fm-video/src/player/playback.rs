//! What the interface knows about the player.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use fm_core::Orientation;

use crate::port::FramePath;

#[cfg(doc)]
use super::{Command, Options};

/// What the player does at the moment, for the controller and the view.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Playback {
    pub stage: Stage,
    pub paused: bool,
    /// The file has reached its end and shows its last frame. [`Command::TogglePause`] starts it
    /// from the beginning.
    pub ended: bool,
    /// Follows the sound. Nobody is woken for it, so a timeline has to ask while it is visible.
    pub position: Duration,
    /// `None` while it is unknown, and for live streams.
    pub duration: Option<Duration>,
    /// The parts of a file from a server that are here, in whole seconds. Empty for local files.
    pub cached: Vec<Range<Duration>>,
    /// Nothing moves because the bytes that come next are not here yet.
    pub waits: bool,
    /// The server did not come back in time. The file has to be opened again.
    pub lost: bool,
    /// Displayed size of the video before `orientation` is applied. `None` for sound alone.
    pub size: Option<[u32; 2]>,
    /// To be applied when a frame is drawn, since the frames are not turned.
    pub orientation: Orientation,
    /// In percent. The scale of mpv: 100 is the volume of the file.
    pub volume: f32,
    pub muted: bool,
    pub speed: f32,
    /// The ends of the A-B loop.
    pub loop_points: [Option<Duration>; 2],
    /// A chosen subtitle track can be hidden all the same.
    pub subtitles_shown: bool,
    pub about: Arc<About>,
    pub frames: FramePath,
    /// Properties of mpv by name, as text: those of [`Options::watch`], and what the last
    /// [`Command::Read`] has found. Lists are in JSON. One that has no value now is missing.
    pub watched: Arc<BTreeMap<String, String>>,
    /// The names of the [`Command::Set`] and the lines of the [`Command::Run`] that mpv did not
    /// take the last time, for instance because this build has no such filter.
    pub refused: Arc<BTreeSet<String>>,
}

/// What the file says about itself.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct About {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    /// Sound and subtitles, in the order of the file.
    pub tracks: Vec<Track>,
    pub chapters: Vec<Chapter>,
    /// Pictures and sound, in the order of the file.
    pub streams: Vec<StreamFacts>,
}

/// How a part of the file is stored. What the file does not say is `None`.
#[derive(Clone, Debug, PartialEq)]
pub struct StreamFacts {
    pub is_sound: bool,
    /// The short name of FFmpeg, for instance `h264`.
    pub codec: Option<String>,
    /// Pictures per second.
    pub frame_rate: Option<f64>,
    /// In Hz.
    pub sample_rate: Option<i64>,
    pub channels: Option<i64>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Track {
    pub kind: TrackKind,
    /// Counts from 1 for each kind.
    pub id: i64,
    /// The name of the file for a track that is not in the film.
    pub title: Option<String>,
    /// As the file has it, mostly a code of three letters.
    pub language: Option<String>,
    pub chosen: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TrackKind {
    Audio,
    Subtitle,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Chapter {
    pub at: Duration,
    pub title: Option<String>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum Stage {
    /// No file is open.
    #[default]
    Idle,
    Opening,
    Ready,
    /// The reason, in the words of mpv or about its library.
    Failed(Arc<str>),
}

impl Playback {
    pub(super) fn new() -> Self {
        Self {
            volume: 100.0,
            speed: 1.0,
            subtitles_shown: true,
            ..Self::default()
        }
    }

    /// Time passes and nothing stands still.
    pub fn is_playing(&self) -> bool {
        self.stage == Stage::Ready && !self.paused && !self.ended && !self.lost
    }

    /// The size on screen at 100%, after the turn.
    pub fn upright_size(&self) -> Option<[u32; 2]> {
        let [width, height] = self.size?;
        Some(if self.orientation.swaps_axes() {
            [height, width]
        } else {
            [width, height]
        })
    }
}
