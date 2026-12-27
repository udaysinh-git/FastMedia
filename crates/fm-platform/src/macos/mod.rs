//! macOS: transparent title bar, traffic lights, open events and the menu bar.
//!
//! The title bar of the system stays, but shows nothing of its own and lies over our strip. Only the
//! traffic lights move, so everything that they do remains native.

mod frame;
mod menu;
mod open;

use objc2::MainThreadMarker;
use objc2_app_kit::NSWindow;
use winit::platform::macos::WindowAttributesExtMacOS;
use winit::window::{Window, WindowAttributes};

use crate::{EventSink, FrameError, WindowFrame};

pub use menu::set_menu;

pub fn install(sink: &EventSink) -> Result<(), FrameError> {
    let mtm = main_thread()?;
    // Tabs would put a bar of their own under the strip.
    NSWindow::setAllowsAutomaticWindowTabbing(false, mtm);
    menu::connect(sink);
    open::listen(mtm, sink)
}

pub fn window_attributes(attributes: WindowAttributes, _: Option<String>) -> WindowAttributes {
    attributes
        .with_titlebar_transparent(true)
        .with_title_hidden(true)
        .with_fullsize_content_view(true)
}

pub fn attach_frame(window: &Window, _: &EventSink) -> Result<Box<dyn WindowFrame>, FrameError> {
    Ok(Box::new(frame::Frame::attach(window, main_thread()?)?))
}

/// The system activates the program by itself when files are opened with it.
pub fn raise(window: &Window, _: Option<&str>) {
    window.focus_window();
}

fn main_thread() -> Result<MainThreadMarker, FrameError> {
    MainThreadMarker::new().ok_or_else(|| FrameError("not on the main thread".into()))
}
