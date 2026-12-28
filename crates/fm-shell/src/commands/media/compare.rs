//! Two to four pictures side by side. Batch 19.

use crate::commands::{CommandDef, Contexts, not_yet};

pub(super) const COMMANDS: &[CommandDef] = &[
    not_yet("view.compare", Contexts::IMAGE),
    not_yet("view.compare_switch", Contexts::COMPARE),
    // The argument is `next` or `previous`.
    not_yet("view.compare_replace", Contexts::COMPARE),
    not_yet("view.compare_remove", Contexts::COMPARE),
    not_yet("view.compare_overlay", Contexts::COMPARE),
];
