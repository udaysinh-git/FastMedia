//! Folders beside this one, and random items. Batch 27.

use crate::commands::{CommandDef, Contexts, not_yet};

pub(super) const COMMANDS: &[CommandDef] = &[
    not_yet("nav.next_folder", Contexts::VIEWER),
    not_yet("nav.previous_folder", Contexts::VIEWER),
    not_yet("nav.random", Contexts::VIEWER),
    not_yet("nav.random_back", Contexts::VIEWER),
];
