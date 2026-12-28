//! Batch 9.

use crate::commands::{CommandDef, Contexts, not_yet};

pub(super) const COMMANDS: &[CommandDef] = &[
    // Starts it, and stops the one that runs.
    not_yet("view.slideshow", Contexts::VIEWER),
    not_yet("view.slideshow_next", Contexts::SLIDESHOW),
    not_yet("view.slideshow_pause", Contexts::SLIDESHOW),
];
