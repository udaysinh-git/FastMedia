//! What the user thinks of a file.

use super::{CommandDef, Contexts};

/// Also for the file in the viewer.
const BOTH: Contexts = Contexts::BROWSER.union(Contexts::VIEWER);

pub const COMMANDS: &[CommandDef] = &[
    CommandDef::planned("files.tag", BOTH),
    CommandDef::planned("files.rate", BOTH),
    CommandDef::planned("files.reject", BOTH),
];
