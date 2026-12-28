use std::path::PathBuf;
use std::sync::Arc;

use winit::event::WindowEvent;
use winit::window::{Window, WindowId};

/// Takes events of the system to the event loop. Called on any thread, must not block.
pub type EventSink = Arc<dyn Fn(PlatformEvent) + Send + Sync>;

/// What reaches the program beside the events of winit.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum PlatformEvent {
    /// The user has opened these in the file manager while the program runs or starts.
    OpenFiles(Vec<PathBuf>),
    /// An entry of the menu bar, as the command name of [`MenuItem::command`].
    Menu(String),
    /// The pointer is over a button of the strip that the system handles, or has left it.
    StripHover(WindowId, Option<StripButton>),
    /// The pointer is at this place in the strip, in physical pixels of the client area, or has
    /// left the window from there. Only Windows, where winit does not hear of it.
    StripPointer(WindowId, Option<[f32; 2]>),
    /// Such a button was clicked.
    StripClick(WindowId, StripButton),
    /// A disk was plugged in or taken away. Only Windows says so, once for each window.
    DrivesChanged,
    /// A media key, a headset or the media panel of the system, see [`crate::MediaPanel`].
    MediaKey(crate::MediaKey),
}

/// The frame of one window. Lives and is used on the thread of the event loop.
pub trait WindowFrame {
    /// Hands over the strip after each layout. Points outside of it belong to the client area.
    fn set_strip(&mut self, layout: &StripLayout);

    /// Whether the parts drawn by the system, such as border and shadow, are dark.
    fn set_dark(&mut self, dark: bool);

    /// The program has to draw minimise, maximise and close itself. False on macOS, and on Linux
    /// with decorations by the server.
    fn draws_buttons(&self) -> bool;

    /// Physical pixels at the left and right end of the strip that belong to the system, such as
    /// the traffic lights. The program draws nothing there. Zero in full screen.
    fn insets(&self) -> [f32; 2] {
        [0.0; 2]
    }

    /// The buttons that the program draws go to the left end of the strip, close first. Only some
    /// Linux desktops are set up like this. The answer can change while the window is open.
    fn buttons_on_left(&self) -> bool {
        false
    }

    /// Looks at input before anything else does: the strip and the borders move and resize the
    /// window. True when the event is used up. Windows and macOS do this without the program.
    fn event(&mut self, _window: &Window, _event: &WindowEvent) -> bool {
        false
    }
}

/// The title strip in physical pixels of the client area.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StripLayout {
    /// Zero hides the strip.
    pub height: f32,
    pub buttons: Vec<(StripButton, StripRect)>,
    /// Places inside the strip that take clicks themselves, such as the folder name. Everything
    /// else in the strip moves the window.
    pub interactive: Vec<StripRect>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StripRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum StripButton {
    Minimize,
    /// Also restores.
    Maximize,
    Close,
}

/// One entry of the menu bar.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MenuItem {
    Command {
        /// Name in the registry, comes back in [`PlatformEvent::Menu`].
        command: String,
        title: String,
        /// Shown at the right, in the form of `keys.toml`.
        key: Option<String>,
        enabled: bool,
        checked: bool,
    },
    Separator,
    Submenu {
        title: String,
        items: Vec<MenuItem>,
    },
}

/// The window still works, with the frame of the system.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
#[error("cannot take over the window frame: {0}")]
pub struct FrameError(pub String);
