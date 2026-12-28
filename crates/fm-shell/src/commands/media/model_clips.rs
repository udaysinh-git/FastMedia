//! Animations of a model. Batch 11.

use crate::commands::{CommandDef, Contexts, not_yet};

pub(super) const COMMANDS: &[CommandDef] = &[
    not_yet("model.play", Contexts::MODEL),
    not_yet("model.next_clip", Contexts::MODEL),
    not_yet("model.previous_clip", Contexts::MODEL),
];
