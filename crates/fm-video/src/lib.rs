//! Video player, frame port, GPU interop and frame extractor.
//!
//! [`Player`] is all that the interface needs. It loads libmpv when the first file is opened,
//! which happens on a thread of its own, and publishes a [`Playback`] and a picture.

mod extract;
mod player;
mod port;
mod software;

pub use extract::{ExtractError, Extractor, Still};
pub use player::StreamFacts;
pub use player::{
    About, Chapter, Command, OpenSource, Options, Playback, Player, Stage, Track, TrackKind, Wake,
};
pub use port::{FramePort, MOST_PIXELS};
