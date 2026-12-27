//! Title strip, open events, menus, drag out, file clipboard and system preferences.
#![allow(unsafe_code)]

mod canvas;
mod libraries;
mod scale;

pub use canvas::paint_canvas;
pub use libraries::missing_library;
pub use scale::expected_scale;
