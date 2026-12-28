//! A close look at a picture. Batch 18.

use crate::commands::{CommandDef, Contexts, not_yet};

pub(super) const COMMANDS: &[CommandDef] = &[
    not_yet("image.warnings", Contexts::IMAGE),
    // The argument is in thirds of a stop.
    not_yet("image.exposure", Contexts::IMAGE),
    not_yet("image.inspect", Contexts::IMAGE),
    not_yet("image.last_seen", Contexts::IMAGE),
];
