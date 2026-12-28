//! Paths, settings, keymap files, stored state and log setup.
//!
//! Nothing here runs a thread. The shell reads the files at the start and writes them after
//! changes have settled.

mod connections;
mod file;
mod folder_views;
mod keys;
mod paths;
mod pins;
mod recent;
mod settings;
mod state;
mod targets;

pub use connections::{Connection, Connections, Protocol, RemoteUrl, UrlError, percent_decode};
pub use keys::{KeyBinding, Keys};
pub use paths::{Paths, UserFolder, user_folders};
pub use pins::Pins;
pub use recent::Recent;
pub use settings::{
    Appearance, AudioOpen, BrowserSettings, CanvasColor, CellShape, DefaultFit, DropRule,
    FileSettings, History, HoverScrub, ImageSettings, Motion, OpenRule, OtherFiles, RawJpeg,
    Settings, Start, StorageSettings, ThemeChoice, ViewerSettings,
};
pub use state::{BrowserView, Sidebar, State, WindowGeometry};
pub use targets::Targets;
