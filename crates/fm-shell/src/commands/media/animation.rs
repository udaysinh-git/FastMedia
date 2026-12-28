//! Animated pictures. Batch 1.

use crate::commands::{CommandDef, Contexts, not_yet};

pub(super) const COMMANDS: &[CommandDef] = &[
    not_yet("image.pause_animation", Contexts::IMAGE),
    not_yet("image.previous_frame", Contexts::IMAGE),
    not_yet("image.next_frame", Contexts::IMAGE),
    not_yet("image.slower", Contexts::IMAGE),
    not_yet("image.faster", Contexts::IMAGE),
    not_yet("image.copy_frame", Contexts::IMAGE),
];
