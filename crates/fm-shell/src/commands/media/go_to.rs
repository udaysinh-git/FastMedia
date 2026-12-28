//! A field for a time, an item or a page.

use crate::commands::{CommandDef, CommandState, Contexts, not_yet};
use crate::viewer::go_to;

pub(super) const COMMANDS: &[CommandDef] = &[CommandDef {
    // With an argument it goes there at once: `1:02:30`, or a number counted from 1.
    run: go_to::ask,
    state: |_| CommandState::Enabled,
    ..not_yet("nav.ask", Contexts::VIEWER)
}];
