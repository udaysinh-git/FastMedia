//! Linux: decorations of the server where it offers them, own buttons elsewhere, and activation
//! tokens.
//!
//! Every X11 window manager decorates. On Wayland the compositor decides: KDE does, GNOME does not.
//! In both cases an empty part of our strip moves the window, through the compositor.

mod buttons;
mod pointer;
#[cfg(test)]
mod tests;
mod wayland;
mod x11;
mod zone;

use std::env;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::dpi::PhysicalPosition;
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::platform::startup_notify::WindowAttributesExtStartupNotify;
use winit::window::{ActivationToken, CursorIcon, UserAttentionType, Window, WindowAttributes};

use crate::{
    EventSink, FrameError, MenuItem, PlatformEvent, StripButton, StripLayout, WindowFrame,
};
use pointer::{Action, Input, Pointer};
use zone::{Client, Zone};

/// Files come through the channel of `fm-instance`, and there is no menu bar.
pub fn install(_: &EventSink) -> Result<(), FrameError> {
    Ok(())
}

/// winit asks the server for decorations unless told otherwise. The first window takes the token
/// that the desktop has given to the program.
pub fn window_attributes(
    attributes: WindowAttributes,
    activation: Option<String>,
) -> WindowAttributes {
    static TAKEN: AtomicBool = AtomicBool::new(false);
    let own = (!TAKEN.swap(true, Ordering::Relaxed)).then(own_token);
    match activation.or(own.flatten()) {
        Some(token) => attributes.with_activation_token(ActivationToken::from_raw(token)),
        None => attributes,
    }
}

fn own_token() -> Option<String> {
    let set = |name| env::var(name).ok().filter(|value| !value.is_empty());
    let is_wayland = set("WAYLAND_DISPLAY").or_else(|| set("WAYLAND_SOCKET"));
    match is_wayland {
        Some(_) => set("XDG_ACTIVATION_TOKEN"),
        None => set("DESKTOP_STARTUP_ID"),
    }
}

pub fn attach_frame(window: &Window, sink: &EventSink) -> Result<Box<dyn WindowFrame>, FrameError> {
    let handle = window.window_handle();
    let handle = handle.map_err(|error| FrameError(error.to_string()))?;
    let mut frame = Frame {
        sink: sink.clone(),
        is_wayland: matches!(handle.as_raw(), RawWindowHandle::Wayland(_)),
        own_buttons: false,
        strip: None,
        pointer: Pointer::default(),
        at: None,
        hover: None,
        edge: false,
    };
    frame.replace_fallback(window);
    Ok(Box::new(frame))
}

/// winit cannot focus a window that exists on Wayland, and on X11 it cannot name the time of the
/// click, without which some window managers only let the taskbar blink.
pub fn raise(window: &Window, activation: Option<&str>) {
    let raw = window.window_handle().map(|handle| handle.as_raw());
    let xid = match raw {
        Ok(RawWindowHandle::Xlib(handle)) => u32::try_from(handle.window).ok(),
        Ok(RawWindowHandle::Xcb(handle)) => Some(handle.window.get()),
        _ => None,
    };
    match (activation, xid) {
        (Some(token), Some(xid)) => x11::raise(xid, token.to_owned()),
        (None, Some(_)) => window.focus_window(),
        (Some(token), None) if wayland::activate(window, token) => {}
        // Without a token the compositor can only mark the window.
        (_, None) => window.request_user_attention(Some(UserAttentionType::Informational)),
    }
}

pub fn set_menu(_: &[MenuItem]) {}

struct Frame {
    sink: EventSink,
    is_wayland: bool,
    /// The compositor draws no decorations.
    own_buttons: bool,
    /// None until the first layout.
    strip: Option<StripLayout>,
    pointer: Pointer,
    /// Where the pointer is inside the window.
    at: Option<PhysicalPosition<f64>>,
    hover: Option<StripButton>,
    /// The pointer has the shape for a border.
    edge: bool,
}

impl Frame {
    /// Hides the plain title bar that winit draws where the compositor offers none. It makes the
    /// window larger than its contents, and nothing else tells that it is there.
    fn replace_fallback(&mut self, window: &Window) {
        if self.is_wayland && window.outer_size() != window.inner_size() {
            window.set_decorations(false);
            self.own_buttons = true;
            buttons::ask(window.id(), &self.sink);
        }
    }

    fn zone(&self, window: &Window) -> Zone {
        let Some(at) = self.at else {
            return Zone::Content;
        };
        let size = window.inner_size();
        let full_screen = window.fullscreen().is_some();
        let client = Client {
            width: size.width as f32,
            height: size.height as f32,
            scale: window.scale_factor() as f32,
            borders: self.own_buttons && !full_screen && !window.is_maximized(),
            full_screen,
        };
        let (x, y) = (at.x as f32, at.y as f32);
        match &self.strip {
            Some(strip) => client.zone(x, y, strip),
            None => client.zone(
                x,
                y,
                &client.first_strip(self.own_buttons, buttons::on_left()),
            ),
        }
    }

    fn show(&mut self, window: &Window, zone: Zone) {
        let button = match zone {
            Zone::Button(button) => Some(button),
            _ => None,
        };
        if self.hover != button {
            self.hover = button;
            (self.sink)(PlatformEvent::StripHover(window.id(), button));
        }
        if let Zone::Edge(direction) = zone {
            window.set_cursor(CursorIcon::from(direction));
            self.edge = true;
        } else if std::mem::take(&mut self.edge) {
            window.set_cursor(CursorIcon::Default);
        }
    }

    fn act(&mut self, window: &Window, action: Action) -> bool {
        let done = match action {
            Action::Pass => return false,
            Action::Eat => Ok(()),
            Action::Move => window.drag_window(),
            Action::Resize(direction) => window.drag_resize_window(direction),
            Action::ToggleMaximized => {
                window.set_maximized(!window.is_maximized());
                Ok(())
            }
            Action::Menu => {
                if let Some(at) = self.at {
                    window.show_window_menu(at);
                }
                Ok(())
            }
            Action::Click(button) => {
                (self.sink)(PlatformEvent::StripClick(window.id(), button));
                Ok(())
            }
        };
        if let Err(error) = done {
            tracing::debug!(%error, "the window manager does not move the window");
        }
        true
    }
}

impl WindowFrame for Frame {
    fn set_strip(&mut self, layout: &StripLayout) {
        if self.strip.as_ref() != Some(layout) {
            self.strip = Some(layout.clone());
        }
    }

    /// The server follows the theme of the desktop, as our own theme does.
    fn set_dark(&mut self, _: bool) {}

    fn draws_buttons(&self) -> bool {
        self.own_buttons
    }

    fn buttons_on_left(&self) -> bool {
        self.own_buttons && buttons::on_left()
    }

    fn event(&mut self, window: &Window, event: &WindowEvent) -> bool {
        let input = match event {
            // The compositor can take its decorations back.
            WindowEvent::Resized(_) => {
                self.replace_fallback(window);
                return false;
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.at = Some(*position);
                Input::Moved(position.x, position.y)
            }
            WindowEvent::CursorLeft { .. } => {
                self.at = None;
                Input::Left
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let pressed = *state == ElementState::Pressed;
                match button {
                    MouseButton::Left if pressed => Input::Press,
                    MouseButton::Left => Input::Release,
                    MouseButton::Right if pressed => Input::RightPress,
                    MouseButton::Right => Input::RightRelease,
                    _ => return false,
                }
            }
            _ => return false,
        };
        let zone = self.zone(window);
        self.show(window, zone);
        let slack = pointer::SLACK * window.scale_factor();
        let action = self.pointer.step(input, zone, slack, Instant::now());
        self.act(window, action)
    }
}
