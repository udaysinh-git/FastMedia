//! Title strip, open events, menus, drag out, file clipboard and system preferences.
#![allow(unsafe_code)]

mod awake;
mod background;
mod canvas;
pub mod clipboard;
mod drag;
mod drives;
mod fatal;
mod libraries;
mod media_keys;
mod memory;
mod notify;
pub mod open_with;
pub mod picture_clip;
mod print;
mod process;
mod scale;
mod strip;
#[cfg_attr(windows, path = "windows/mod.rs")]
#[cfg_attr(target_os = "macos", path = "macos/mod.rs")]
#[cfg_attr(not(any(windows, target_os = "macos")), path = "linux/mod.rs")]
mod system;
mod time;
mod unplug;
mod usual;
mod volume;
pub mod wallpaper;

use winit::window::{Window, WindowAttributes};

pub use awake::{Awake, KeepAwake};
pub use background::{PowerStatus, background_thread, free_space, is_fixed_disk, power_status};
pub use canvas::paint_canvas;
pub use drives::Drive;
#[cfg(windows)]
pub use drives::drives;
pub use fatal::show_error;
pub use libraries::missing_library;
pub use media_keys::{Cover, MediaKey, MediaPanel, NowPlaying};
pub use memory::{MemoryStatus, memory_status};
pub use notify::notify;
pub use process::{attach_console, cpu_time, end_process, process_age, step_back};
pub use scale::expected_scale;
pub use strip::{
    EventSink, FrameError, MenuItem, PlatformEvent, StripButton, StripLayout, StripRect,
    WindowFrame,
};
pub use time::{date_text, decimal_mark, local_time};
pub use unplug::can_be_unplugged;
pub use usual::{double_click_time, high_contrast, reduces_motion};
pub use volume::volume_of;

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

/// Brings an open window to the front because the user has opened something in it. `activation` is
/// the token of the process that was started for it. Wayland gives no focus without one.
pub fn raise(window: &Window, activation: Option<&str>) {
    if window.is_minimized() == Some(true) {
        window.set_minimized(false);
    }
    system::raise(window, activation);
}

/// Replaces the menu bar. The first entry is the menu with the name of the program. Only macOS has
/// a menu bar.
///
/// Commands that begin with `system.` are carried out by the system: `about`, `services`, `hide`,
/// `hide_others`, `show_all`, `minimize` and `zoom`.
pub fn set_menu(items: &[MenuItem]) {
    system::set_menu(items);
}
