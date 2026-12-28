//! Commands with a key that no batch of docs/research/09-viewer-gaps.md builds. Whoever builds one
//! takes its line out of here.

use crate::commands::{CommandDef, Contexts, not_yet};

pub(super) const COMMANDS: &[CommandDef] = &[
    not_yet("app.palette", Contexts::EVERYWHERE),
    not_yet("app.keys", Contexts::EVERYWHERE),
    not_yet("app.settings", Contexts::EVERYWHERE),
    not_yet("app.undo", Contexts::EVERYWHERE),
    not_yet("app.redo", Contexts::EVERYWHERE),
    not_yet("app.scale_up", Contexts::EVERYWHERE),
    not_yet("app.scale_down", Contexts::EVERYWHERE),
    not_yet("app.scale_reset", Contexts::EVERYWHERE),
    not_yet("window.next_region", Contexts::EVERYWHERE),
    not_yet("window.previous_region", Contexts::EVERYWHERE),
    not_yet("model.projection", Contexts::PANORAMA),
    not_yet("model.stereo_layout", Contexts::PANORAMA),
];
