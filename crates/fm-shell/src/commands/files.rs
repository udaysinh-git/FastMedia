//! Trash, rename and new folders.

use super::{CommandDef, Contexts};

/// Also for the file in the viewer.
const BOTH: Contexts = Contexts::BROWSER.union(Contexts::VIEWER);

pub const COMMANDS: &[CommandDef] = &[
    CommandDef::planned("files.trash", BOTH),
    CommandDef::planned("files.delete", BOTH),
    CommandDef::planned("files.rename", BOTH),
    // From the field in the grid, with `keep`, `next` or `drop`: `GridState::rename` has the name.
    CommandDef::planned("files.rename_to", Contexts::BROWSER),
    CommandDef::planned("files.new_folder", Contexts::BROWSER),
    // The selection goes into it.
    CommandDef::planned("files.new_folder_with", Contexts::BROWSER),
    CommandDef::planned("files.undo", BOTH),
];
