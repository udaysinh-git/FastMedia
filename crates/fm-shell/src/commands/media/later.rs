//! Commands with a key that no batch of docs/research/09-viewer-gaps.md builds. Whoever builds one
//! takes its line out of here.

use crate::commands::files::{can_redo, command, enabled, redo, undo};
use crate::commands::{CommandDef, Contexts, not_yet};

pub(super) const COMMANDS: &[CommandDef] = &[
    // Changes to files are all that can be undone so far.
    command("app.undo", Contexts::EVERYWHERE, undo, enabled),
    command("app.redo", Contexts::EVERYWHERE, redo, can_redo),
    not_yet("app.scale_up", Contexts::EVERYWHERE),
    not_yet("app.scale_down", Contexts::EVERYWHERE),
    not_yet("app.scale_reset", Contexts::EVERYWHERE),
    not_yet("window.next_region", Contexts::EVERYWHERE),
    not_yet("window.previous_region", Contexts::EVERYWHERE),
    not_yet("model.projection", Contexts::PANORAMA),
    not_yet("model.stereo_layout", Contexts::PANORAMA),
];
