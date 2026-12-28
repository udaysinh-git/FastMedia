//! Theme, fonts, icons, text and the component kit.
//!
//! Components take plain data and return what the user did. This crate does not know the engine.

pub mod audio;
pub mod controller;
pub mod edge;
pub mod facts;
pub mod filmstrip;
pub mod grid;
mod list;
pub mod palette;
pub mod text;
pub mod theme;
pub mod timeline;
mod waveform;
pub mod widgets;

pub use controller::ControllerModel;
pub use text::TextId;
pub use theme::Theme;
