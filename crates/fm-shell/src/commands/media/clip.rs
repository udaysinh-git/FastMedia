//! Pictures to and from the clipboard. Batch 6.

use crate::commands::{CommandDef, Contexts, not_yet};

pub(super) const COMMANDS: &[CommandDef] = &[not_yet("image.paste", Contexts::VIEWER)];
