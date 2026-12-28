//! Paths, settings, keymap files, stored state and log setup.
//!
//! Nothing here runs a thread. The shell reads the files at the start and writes them after
//! changes have settled.

mod connections;
mod file;
mod folder_views;
mod keys;
mod last_commands;
mod paths;
mod pins;
mod progress;
mod recent;
mod s3;
pub mod schema;
mod settings;
mod state;
mod targets;
mod transfers;

pub use connections::{
    Connection, Connections, PasteError, Pasted, Protocol, RemoteUrl, UrlError, percent_decode,
};
pub use keys::{KeyBinding, Keys};
pub use last_commands::LastCommands;
pub use paths::{Paths, UserFolder, user_folders};
pub use pins::Pins;
pub use progress::{FilePlace, FolderTracks, Progress, TrackChoice};
pub use recent::Recent;
pub use s3::{Missing, USUAL_REGION, s3_host, s3_region};
pub use schema::{Setting, SettingValue};
pub use settings::{
    Appearance, AudioOpen, BrowserSettings, CanvasColor, CellShape, DefaultFit, DropRule,
    FileSettings, FolderThumbs, History, HoverScrub, ImageSettings, Motion, OpenRule, OtherFiles,
    RawJpeg, Settings, Start, StorageSettings, ThemeChoice, ViewerSettings,
};
// Of the viewer, in `settings/media.rs`.
pub use settings::{
    Adjust, AtEnd, AtFolderEnd, ColorFormat, CropBars, Deinterlace, DocumentSettings, FilmClick,
    FrameFormat, Loudness, ModelBackground, ModelSettings, ModelUnit, PlaybackSettings, Previews,
    RawDetail, RememberSpeed, Repeat, ShotSize, ShowSubtitles, SlideshowOrder, SlideshowSettings,
    SubtitleSearch, SubtitleSettings, ToneMapping, WhenPaging,
};
// Of servers, in `settings/remote.rs`.
pub use settings::{
    CacheSettings, Conflict, RemoteSettings, ThumbsWithoutServer, TransferSettings, VideoSettings,
    VideoThumbs,
};
pub use state::{BrowserView, Sidebar, Sound, State, ViewerLook, WindowGeometry};
pub use targets::Targets;
pub use transfers::{KeptPlace, KeptTransfer, Transfers};
