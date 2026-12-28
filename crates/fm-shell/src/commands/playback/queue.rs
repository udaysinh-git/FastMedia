//! What plays next, and when it stops.

use crate::commands::{CommandDef, Contexts, not_yet};

pub(super) const COMMANDS: &[CommandDef] = &[
    not_yet("playback.repeat", Contexts::PLAYBACK),
    not_yet("playback.shuffle", Contexts::PLAYBACK),
    not_yet("playback.lyrics", Contexts::PLAYBACK),
    not_yet("playback.enqueue", Contexts::BROWSER),
];
