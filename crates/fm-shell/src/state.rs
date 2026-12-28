//! What a window shows. Changes in three places only: `commands::run`, the handling of engine
//! events, and the motion step at the start of a frame. Screens read it and return commands.

use std::sync::Arc;

use fm_config::Settings;
use fm_core::{ItemId, SetId, ViewId};

use crate::browser::BrowserState;
use crate::commands::CommandId;
use crate::files::WindowFiles;
use crate::offer::Offers;
use crate::palette::WindowPalette;
use crate::places::WindowPlaces;
use crate::redraw::Dirty;
use crate::settings::SettingsPage;
use crate::transition::Flights;
use crate::viewer::ViewerState;

/// One window without its winit, egui and GPU parts, so that tests can build one.
pub struct WindowState {
    /// Also the key of the window in the shell.
    pub view: ViewId,
    pub mode: Mode,
    pub set: Option<SetId>,
    pub focus: Option<ItemId>,
    pub viewer: ViewerState,
    pub browser: BrowserState,
    /// The open dialog about a server.
    pub places: WindowPlaces,
    /// Operations on files and their dialogs.
    pub files: WindowFiles,
    /// Notices whose button runs a command.
    pub offers: Offers,
    /// What the user has chosen. Changes for all windows at once.
    pub settings: Arc<Settings>,
    /// The page that shows them, over everything else in the window.
    pub page: SettingsPage,
    /// The list of all commands, over the page as well.
    pub palette: WindowPalette,
    /// The picture on its way between the two.
    pub(crate) flights: Flights,
    /// What Esc removes besides full screen and the viewer, in the order in which it was opened.
    pub layers: Vec<Layer>,
    pub full_screen: bool,
    pub on_top: bool,
    /// The user holds files over the window.
    pub drop_waits: bool,
    /// The command that a held key repeats, from its first repeat to the release of the key. Empty
    /// again as soon as the command no longer applies, for instance at the end of the folder. When
    /// it is a `nav` command, `fm_core::Nav::held` is true.
    pub held: Option<CommandId>,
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
            browser: BrowserState::default(),
            places: WindowPlaces::default(),
            files: WindowFiles::default(),
            offers: Offers::default(),
            settings: Arc::default(),
            page: SettingsPage::default(),
            palette: WindowPalette::default(),
            flights: Flights::default(),
            layers: Vec::new(),
            full_screen: false,
            on_top: false,
            drop_waits: false,
            held: None,
            dirty: Dirty::all(),
        }
    }

    /// What the next Esc removes: the first one in the order of [`Layer`]. Full screen and the
    /// viewer count without an entry in `layers`.
    pub fn top_layer(&self) -> Option<Layer> {
        let full_screen = self.full_screen.then_some(Layer::FullScreen);
        let viewer = (self.mode != Mode::Browser).then_some(Layer::Viewer);
        let open = self.layers.iter().copied();
        // One that was opened by key and not pinned.
        let panel = self.viewer.panels.edges.is_open_by_key();
        let panel = panel.then_some(Layer::PinnedPanel);
        open.chain(panel).chain(full_screen).chain(viewer).min()
    }

    /// Removes the newest layer of this kind.
    pub fn remove_layer(&mut self, layer: Layer) {
        let edges = &mut self.viewer.panels.edges;
        if layer == Layer::PinnedPanel && edges.is_open_by_key() {
            edges.close_unpinned();
            self.dirty |= Dirty::UI;
            return;
        }
        if let Some(index) = self.layers.iter().rposition(|open| *open == layer) {
            self.layers.remove(index);
            self.dirty |= Dirty::UI;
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
