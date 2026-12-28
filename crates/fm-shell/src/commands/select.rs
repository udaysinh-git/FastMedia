//! More ways to select.

use super::{CommandDef, Contexts};

pub const COMMANDS: &[CommandDef] = &[
    CommandDef::planned("browse.invert_selection", Contexts::BROWSER),
    CommandDef::planned("browse.select_kind", Contexts::BROWSER),
    CommandDef::planned("browse.select_pattern", Contexts::BROWSER),
];
