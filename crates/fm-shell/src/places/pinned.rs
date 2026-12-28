//! Folders that the user keeps at the top of the sidebar.

use crate::commands::{CommandDef, Contexts};

/// With a path or an address, or for the folder in the browser.
pub(crate) const COMMANDS: &[CommandDef] = &[
    CommandDef::planned("places.pin", Contexts::BROWSER),
    CommandDef::planned("places.unpin", Contexts::BROWSER),
];
