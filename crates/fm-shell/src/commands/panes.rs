//! Other ways to look at a folder. Each part of the browser has its commands beside its code, and this
//! file only holds the names of the parts that have none yet.

use super::{CommandDef, Contexts};

pub const COMMANDS: &[CommandDef] = &[
    CommandDef::planned("browse.grid", Contexts::BROWSER),
    CommandDef::planned("browse.list", Contexts::BROWSER),
    CommandDef::planned("browse.preview", Contexts::BROWSER),
    CommandDef::planned("browse.search", Contexts::BROWSER),
    CommandDef::planned("browse.group", Contexts::BROWSER),
    CommandDef::planned("browse.properties", Contexts::BROWSER),
];
