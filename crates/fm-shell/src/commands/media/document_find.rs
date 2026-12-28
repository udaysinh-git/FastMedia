//! Batch 25.

use crate::commands::{CommandDef, Contexts, not_yet};

pub(super) const COMMANDS: &[CommandDef] = &[not_yet("view.document_find", Contexts::DOCUMENT)];
