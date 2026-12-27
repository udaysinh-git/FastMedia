//! Which part of the window a point belongs to. No calls into the system.

use windows_sys::Win32::UI::WindowsAndMessaging::{
    HTBORDER, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCAPTION, HTCLIENT, HTCLOSE, HTLEFT,
    HTMAXBUTTON, HTMINBUTTON, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT,
};

use crate::{StripButton, StripLayout, StripRect};

/// The top border lies inside the client area. The other three are the invisible borders that
/// Windows keeps around the window. All sizes here are logical pixels.
const TOP_BORDER: f32 = 6.0;
/// How far a corner reaches along each side.
const CORNER: i32 = 16;
/// The strip of the viewer in the UI spec, for the time before the first layout.
const STRIP_HEIGHT: f32 = 32.0;
const BUTTON_WIDTH: f32 = 46.0;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Shape {
    Normal,
    /// No borders to pull at.
    Maximized,
    /// No borders, and the strip does not move the window.
    FullScreen,
}

/// The client area that a point is compared with.
#[derive(Clone, Copy, Debug)]
pub struct Client {
    pub width: i32,
    pub height: i32,
    pub scale: f32,
    pub shape: Shape,
}

impl Client {
    /// The answer to `WM_NCHITTEST` for a point in client coordinates.
    pub fn zone(self, x: i32, y: i32, strip: &StripLayout) -> u32 {
        if self.shape == Shape::Normal
            && let Some(border) = self.border(x, y)
        {
            return border;
        }
        if x < 0 || y < 0 || x >= self.width || y >= self.height {
            return HTBORDER;
        }
        let inside = |rect: &StripRect| contains(rect, x as f32, y as f32);
        if y as f32 >= strip.height {
            return HTCLIENT;
        }
        if let Some((button, _)) = strip.buttons.iter().find(|(_, rect)| inside(rect)) {
            return code(*button);
        }
        if self.shape == Shape::FullScreen || strip.interactive.iter().any(inside) {
            return HTCLIENT;
        }
        HTCAPTION
    }

    fn border(self, x: i32, y: i32) -> Option<u32> {
        let corner = (CORNER as f32 * self.scale).round() as i32;
        let (left, right) = (x < corner, x >= self.width - corner);
        let (top, bottom) = (y < corner, y >= self.height - corner);
        if y < (TOP_BORDER * self.scale).round() as i32 {
            Some(match (left, right) {
                (true, _) => HTTOPLEFT,
                (_, true) => HTTOPRIGHT,
                _ => HTTOP,
            })
        } else if y >= self.height {
            Some(match (left, right) {
                (true, _) => HTBOTTOMLEFT,
                (_, true) => HTBOTTOMRIGHT,
                _ => HTBOTTOM,
            })
        } else if x < 0 {
            Some(match (top, bottom) {
                (true, _) => HTTOPLEFT,
                (_, true) => HTBOTTOMLEFT,
                _ => HTLEFT,
            })
        } else if x >= self.width {
            Some(match (top, bottom) {
                (true, _) => HTTOPRIGHT,
                (_, true) => HTBOTTOMRIGHT,
                _ => HTRIGHT,
            })
        } else {
            None
        }
    }

    /// The strip until the first layout, so that the buttons work from the first frame.
    pub fn first_strip(self) -> StripLayout {
        let height = (STRIP_HEIGHT * self.scale).round();
        let width = (BUTTON_WIDTH * self.scale).round();
        let button = |button, from_right: f32| {
            let rect = StripRect {
                x: self.width as f32 - from_right * width,
                y: 0.0,
                width,
                height,
            };
            (button, rect)
        };
        StripLayout {
            height,
            buttons: vec![
                button(StripButton::Minimize, 3.0),
                button(StripButton::Maximize, 2.0),
                button(StripButton::Close, 1.0),
            ],
            interactive: Vec::new(),
        }
    }
}

fn contains(rect: &StripRect, x: f32, y: f32) -> bool {
    x >= rect.x && x < rect.x + rect.width && y >= rect.y && y < rect.y + rect.height
}

fn code(button: StripButton) -> u32 {
    match button {
        StripButton::Minimize => HTMINBUTTON,
        StripButton::Maximize => HTMAXBUTTON,
        StripButton::Close => HTCLOSE,
    }
}

/// The button behind an answer to `WM_NCHITTEST`.
pub fn button(code: usize) -> Option<StripButton> {
    match u32::try_from(code).ok()? {
        HTMINBUTTON => Some(StripButton::Minimize),
        HTMAXBUTTON => Some(StripButton::Maximize),
        HTCLOSE => Some(StripButton::Close),
        _ => None,
    }
}
