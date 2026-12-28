//! Files in other programs.

use fm_core::{ItemId, MediaKind};

use super::{CommandCx, CommandDef, Contexts};

/// Also for the file in the viewer.
const BOTH: Contexts = Contexts::BROWSER.union(Contexts::VIEWER);

pub const COMMANDS: &[CommandDef] = &[
    CommandDef::planned("files.reveal", BOTH),
    CommandDef::planned("files.open_external", BOTH),
    CommandDef::planned("files.open_with", BOTH),
    CommandDef::planned("files.copy_path", BOTH),
];

/// For a file that no viewer shows: opens it in the program of the system, or shows a program in the
/// file manager. False when the viewer opens it.
pub(super) fn open_other(_cx: &mut CommandCx<'_>, _item: ItemId, _kind: MediaKind) -> bool {
    false
}
