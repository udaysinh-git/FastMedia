//! Changes to a picture and saving them. Batches 8 and 20 and row 79.

use crate::commands::{CommandDef, Contexts, not_yet};

pub(super) const COMMANDS: &[CommandDef] = &[
    not_yet("edit.save", Contexts::IMAGE),
    not_yet("edit.crop", Contexts::IMAGE),
    not_yet("edit.apply", Contexts::TOOL),
    not_yet("edit.discard", Contexts::IMAGE),
    not_yet("edit.resize", Contexts::IMAGE),
    not_yet("edit.save_as", Contexts::IMAGE),
    not_yet("edit.adjust", Contexts::IMAGE),
    not_yet("edit.draw", Contexts::IMAGE),
];
