//! Light and materials of a model. Batch 22.

use crate::commands::{CommandDef, Contexts, not_yet};

pub(super) const COMMANDS: &[CommandDef] = &[
    not_yet("model.channel", Contexts::MODEL),
    not_yet("model.faces", Contexts::MODEL),
    // 1 is brighter and -1 darker.
    not_yet("model.light", Contexts::MODEL),
    not_yet("model.shadow", Contexts::MODEL),
    not_yet("model.background", Contexts::MODEL),
];
