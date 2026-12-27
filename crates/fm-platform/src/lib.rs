//! Title strip, open events, menus, drag out, file clipboard and system preferences.
#![allow(unsafe_code)]

mod canvas;
mod libraries;
mod memory;
mod scale;
mod strip;
#[cfg_attr(windows, path = "windows/mod.rs")]
#[cfg_attr(target_os = "macos", path = "macos/mod.rs")]
#[cfg_attr(not(any(windows, target_os = "macos")), path = "linux/mod.rs")]
mod system;

use winit::window::{Window, WindowAttributes};

pub use canvas::paint_canvas;
pub use libraries::missing_library;
pub use memory::{MemoryStatus, memory_status};
pub use scale::expected_scale;
pub use strip::{
    EventSink, FrameError, MenuItem, PlatformEvent, StripButton, StripLayout, StripRect,
    WindowFrame,
};

/// Hooks into the program: files that the system opens, and the menu bar on macOS.
///
/// Call it once on the main thread, after the event loop was created and before it runs. Where a
/// system has nothing to hook, it does nothing.
pub fn install(sink: &EventSink) -> Result<(), FrameError> {
    system::install(sink)
}

/// Adds what the title strip of this system needs to the attributes of a window that is about to
/// be created. `activation` is the token of the caller on Wayland and X11.
pub fn window_attributes(
    attributes: WindowAttributes,
    activation: Option<String>,
) -> WindowAttributes {
    system::window_attributes(attributes, activation)
}

/// Takes over the frame of a window that is still hidden. Call it on the thread of the event loop.
/// The frame goes back to normal when the result is dropped, which must happen before the window
/// closes.
pub fn attach_frame(window: &Window, sink: &EventSink) -> Result<Box<dyn WindowFrame>, FrameError> {
    system::attach_frame(window, sink)
}

/// Replaces the menu bar. Only macOS has one.
pub fn set_menu(items: &[MenuItem]) {
    system::set_menu(items);
}
