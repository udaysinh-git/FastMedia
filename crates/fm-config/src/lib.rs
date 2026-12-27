//! Paths, settings, keymap files, stored state and log setup.
//!
//! Nothing here runs a thread. The shell reads the files at the start and writes them after
//! changes have settled.

mod connections;
mod file;
mod keys;
mod paths;
mod settings;
mod state;

pub use connections::{Connection, Connections, Protocol, RemoteUrl, UrlError, percent_decode};
pub use keys::{KeyBinding, Keys};
pub use paths::{Paths, UserFolder, user_folders};
pub use settings::{
    Appearance, CanvasColor, DefaultFit, ImageSettings, Motion, OpenRule, Settings, ThemeChoice,
    ViewerSettings,
};
pub use state::{Sidebar, State, WindowGeometry};
