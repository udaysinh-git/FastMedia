//! Windows: subclassed window with an own title strip, snap layouts and resize borders.
//!
//! The window keeps all styles of a normal window, so snap, shadow, animations and the window menu
//! stay those of the system. Only the caption is given to the client area.

mod hit;
mod subclass;
mod taskbar;
#[cfg(test)]
mod tests;

use std::rc::Rc;

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
use windows::core::{HSTRING, h};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use winit::window::{Window, WindowAttributes};

use crate::{EventSink, FrameError, MenuItem, StripLayout, WindowFrame};
use subclass::State;

/// Under this id Windows groups the windows and finds the name of the program. The installer gives
/// it to the shortcut.
const APP_ID: &HSTRING = h!("FastMedia.FastMedia");

/// Files come through the channel of `fm-instance`, and there is no menu bar.
pub fn install(_: &EventSink) -> Result<(), FrameError> {
    // SAFETY: the id is a static string that ends with a zero.
    if let Err(error) = unsafe { SetCurrentProcessExplicitAppUserModelID(APP_ID) } {
        tracing::debug!(%error, "Windows does not take the id of the program");
    }
    Ok(())
}

/// winit's decorations stay on. They carry the styles that snap and the shadow need.
pub fn window_attributes(attributes: WindowAttributes, _: Option<String>) -> WindowAttributes {
    attributes
}

pub fn attach_frame(window: &Window, sink: &EventSink) -> Result<Box<dyn WindowFrame>, FrameError> {
    let handle = window.window_handle();
    let handle = handle.map_err(|error| FrameError(error.to_string()))?;
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return Err(FrameError("not a Win32 window".into()));
    };
    let hwnd = handle.hwnd.get() as HWND;
    let state = State::attach(hwnd, window.id(), sink.clone())?;
    Ok(Box::new(Frame {
        hwnd,
        state,
        dark: None,
    }))
}

/// The process that was started has passed on its right to set the foreground window.
pub fn raise(window: &Window, _: Option<&str>) {
    window.focus_window();
}

pub fn set_menu(_: &[MenuItem]) {}

struct Frame {
    hwnd: HWND,
    state: Rc<State>,
    dark: Option<bool>,
}

impl WindowFrame for Frame {
    fn set_strip(&mut self, layout: &StripLayout) {
        self.state.set_strip(layout);
    }

    fn set_dark(&mut self, dark: bool) {
        if self.dark.replace(dark) != Some(dark) {
            set_dark(self.hwnd, dark);
        }
    }

    fn draws_buttons(&self) -> bool {
        true
    }
}

impl Drop for Frame {
    /// The caption comes back with the next change of the frame. Forcing one here would show it
    /// for a moment in every window that closes.
    fn drop(&mut self) {
        self.state.detach(self.hwnd);
    }
}

fn set_dark(hwnd: HWND, dark: bool) {
    /// The same attribute in Windows 10 before version 2004.
    const BEFORE_2004: u32 = 19;
    let value = i32::from(dark);
    for attribute in [DWMWA_USE_IMMERSIVE_DARK_MODE as u32, BEFORE_2004] {
        // SAFETY: the value is a BOOL that outlives the call. A dead window gives an error.
        let result =
            unsafe { DwmSetWindowAttribute(hwnd, attribute, (&raw const value).cast(), 4) };
        if result >= 0 {
            return;
        }
    }
    tracing::debug!("the window border keeps the colour of the system");
}
