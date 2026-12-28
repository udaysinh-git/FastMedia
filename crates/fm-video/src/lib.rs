//! Video player, frame port, GPU interop and frame extractor.
//!
//! [`Player`] is all that the interface needs. It loads libmpv when the first file is opened,
//! which happens on a thread of its own, and publishes a [`Playback`] and a picture.

mod clip;
mod crop;
mod extract;
mod extract_ffmpeg;
mod films;
mod interop;
mod peaks;
mod player;
mod port;
mod software;
mod tone;

pub use crop::{BARS_FOUND, BarFinder, Kept, bars_filter};
pub use extract::{ExtractError, Extractor, Still};
pub use extract_ffmpeg::{
    FilmError, FilmStill, StillTimes, film_still, film_still_at, film_still_from,
};
pub use films::Films;
pub use fm_mpv_sys::use_library;
pub use player::{
    About, Chapter, Command, OpenSource, Options, Playback, Player, Stage, StreamFacts, Track,
    TrackKind, Wake, file_name,
};
pub use port::{Drawn, FramePath, FramePort, FrameReport, Frames, PortError};
