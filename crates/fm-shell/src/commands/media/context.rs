//! The menu of the viewer. Batch 1.

use crate::commands::{CommandDef, CommandState, Contexts, not_yet};
use crate::viewer::context;

pub(super) const COMMANDS: &[CommandDef] = &[CommandDef {
    run: |cx| context::open(&mut cx.window.viewer),
    state: |_| CommandState::Enabled,
    ..not_yet("view.context_menu", Contexts::VIEWER)
}];
