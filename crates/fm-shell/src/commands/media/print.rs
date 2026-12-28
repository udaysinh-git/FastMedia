//! Batch 26.

use crate::commands::{CommandDef, Contexts, not_yet};

pub(super) const COMMANDS: &[CommandDef] = &[not_yet("files.print", Contexts::VIEWER)];
