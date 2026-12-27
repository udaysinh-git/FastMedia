//! What a window shows. Changes in three places only: `commands::run`, the handling of engine
//! events, and the motion step at the start of a frame. Screens read it and return commands.

use fm_core::{ItemId, SetId, ViewId};

use crate::redraw::Dirty;
use crate::viewer::ViewerState;

/// One window without its winit, egui and GPU parts, so that tests can build one.
pub struct WindowState {
    /// Also the key of the window in the shell.
    pub view: ViewId,
    pub mode: Mode,
    pub set: Option<SetId>,
    pub focus: Option<ItemId>,
    pub viewer: ViewerState,
    /// What Esc removes, the last one first.
    pub layers: Vec<Layer>,
    pub full_screen: bool,
    /// Set by everything that changes the state. The loop clears it with the frame.
    pub dirty: Dirty,
}

impl WindowState {
    pub fn new(view: ViewId, mode: Mode) -> Self {
        Self {
            view,
            mode,
            set: None,
            focus: None,
            viewer: ViewerState::default(),
            layers: Vec::new(),
            full_screen: false,
            dirty: Dirty::all(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    Browser,
    Viewer {
        from: Origin,
    },
    /// The short viewer over the grid on Space.
    Look,
}

/// Where the last Esc leads.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Origin {
    /// Back to the grid.
    Browser,
    /// The file came from the system: closes the window.
    System,
}

/// In the order in which Esc removes them.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum Layer {
    /// A menu or dialog.
    Popup,
    Tool,
    PinnedPanel,
    FullScreen,
    Viewer,
}
