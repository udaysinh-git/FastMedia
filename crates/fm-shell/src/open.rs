//! Which window takes files that arrive from the system. M1.13 fills this file.

use std::path::PathBuf;

use fm_config::OpenRule;
use fm_core::ViewId;

use crate::state::{Mode, Origin};

/// Files that were opened together, from the command line, another instance or the system.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct OpenRequest {
    /// Absolute. A single folder opens the browser. Empty opens the start page.
    pub paths: Vec<PathBuf>,
    pub new_window: bool,
    /// Lets the window come to the front on Wayland and X11.
    pub activation: Option<String>,
}

/// What [`place_open`] has to know about an open window.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WindowSummary {
    pub view: ViewId,
    pub mode: Mode,
    /// Playing, comparing or with unsaved edits, so its contents must not be replaced.
    pub busy: bool,
    /// Rises with every focus. The window with the highest number was used last.
    pub last_used: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Placement {
    New { mode: Mode },
    Reuse(ViewId),
}

/// The table "Which mode opens" of the UI spec, section 3. A pure function: looks at no file, so
/// the caller says in `is_folder` whether the only path is a folder.
pub fn place_open(
    _request: &OpenRequest,
    _is_folder: bool,
    _windows: &[WindowSummary],
    _rule: OpenRule,
) -> Placement {
    Placement::New {
        mode: Mode::Viewer {
            from: Origin::System,
        },
    }
}
