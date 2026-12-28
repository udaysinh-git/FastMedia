//! A field for a time, an item or a page. Batch 1.

use crate::commands::{CommandDef, Contexts, not_yet};

pub(super) const COMMANDS: &[CommandDef] = &[not_yet("nav.ask", Contexts::VIEWER)];
