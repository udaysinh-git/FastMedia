//! Batch 24.

use crate::commands::{CommandDef, Contexts, not_yet};

pub(super) const COMMANDS: &[CommandDef] = &[
    not_yet("view.document_back", Contexts::DOCUMENT),
    not_yet("view.document_outline", Contexts::DOCUMENT),
    not_yet("view.document_margins", Contexts::DOCUMENT),
    not_yet("view.document_dark", Contexts::DOCUMENT),
];
