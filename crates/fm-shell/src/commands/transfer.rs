//! Files that go to another folder, by the clipboard or directly.

use super::{CommandDef, Contexts};

/// Also for the file in the viewer.
const BOTH: Contexts = Contexts::BROWSER.union(Contexts::VIEWER);

pub const COMMANDS: &[CommandDef] = &[
    CommandDef::planned("files.copy", BOTH),
    CommandDef::planned("files.cut", Contexts::BROWSER),
    CommandDef::planned("files.paste", Contexts::BROWSER),
    CommandDef::planned("files.copy_to", BOTH),
    CommandDef::planned("files.move_to", BOTH),
    CommandDef::planned("files.cancel", BOTH),
];
