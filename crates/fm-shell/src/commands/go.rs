//! Ways to another folder besides the grid.

use std::path::Path;

use super::{CommandCx, CommandDef, Contexts};

pub const COMMANDS: &[CommandDef] = &[
    CommandDef::planned("browse.edit_path", Contexts::BROWSER),
    CommandDef::planned("browse.next_folder", Contexts::BROWSER),
    CommandDef::planned("browse.previous_folder", Contexts::BROWSER),
    CommandDef::planned("browse.open_in_window", Contexts::BROWSER),
];

/// A middle click on a folder, in the grid, the path or the sidebar. False when it opens here.
pub(super) fn open_in_window(_cx: &mut CommandCx<'_>, _folder: &Path) -> bool {
    false
}
