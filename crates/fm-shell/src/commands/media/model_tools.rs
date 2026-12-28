//! Lengths, parts and pictures of a model. Batches 10, 22 and 23 and row 80.

use crate::commands::{CommandDef, Contexts, not_yet};

pub(super) const COMMANDS: &[CommandDef] = &[
    not_yet("model.perspective", Contexts::MODEL),
    not_yet("model.turntable", Contexts::MODEL),
    // The argument is `mm`, `cm`, `inch` or `m`.
    not_yet("model.unit", Contexts::MODEL),
    not_yet("model.save_view", Contexts::MODEL),
    not_yet("model.copy_view", Contexts::MODEL),
    not_yet("model.measure", Contexts::MODEL),
    not_yet("model.section", Contexts::MODEL),
    not_yet("model.parts", Contexts::MODEL),
    not_yet("model.hide_part", Contexts::MODEL),
    not_yet("model.show_parts", Contexts::MODEL),
    not_yet("model.check", Contexts::MODEL),
    not_yet("model.explode", Contexts::MODEL),
];
