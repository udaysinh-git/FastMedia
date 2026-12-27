//! Which part of the window a point belongs to. No calls into the system.

use winit::window::ResizeDirection;

use crate::{StripButton, StripLayout, StripRect};

/// The borders lie inside the window, because nothing outside of it belongs to us. Logical pixels.
const BORDER: f32 = 6.0;
/// How far a corner reaches along each side.
const CORNER: f32 = 16.0;
/// The strip of the viewer in the UI spec, for the time before the first layout.
const STRIP_HEIGHT: f32 = 32.0;
const BUTTON_WIDTH: f32 = 46.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Zone {
    /// Belongs to the program.
    Content,
    /// Moves the window.
    Strip,
    Button(StripButton),
    Edge(ResizeDirection),
}

/// The window that a point is compared with, in physical pixels.
#[derive(Clone, Copy, Debug)]
pub struct Client {
    pub width: f32,
    pub height: f32,
    pub scale: f32,
    /// The sides resize the window.
    pub borders: bool,
    /// The strip does not move the window.
    pub full_screen: bool,
}

impl Client {
    pub fn zone(self, x: f32, y: f32, strip: &StripLayout) -> Zone {
        if self.borders
            && let Some(direction) = self.edge(x, y)
        {
            return Zone::Edge(direction);
        }
        let inside = |rect: &StripRect| {
            x >= rect.x && x < rect.x + rect.width && y >= rect.y && y < rect.y + rect.height
        };
        if y >= strip.height {
            return Zone::Content;
        }
        if let Some((button, _)) = strip.buttons.iter().find(|(_, rect)| inside(rect)) {
            return Zone::Button(*button);
        }
        if self.full_screen || strip.interactive.iter().any(inside) {
            return Zone::Content;
        }
        Zone::Strip
    }

    fn edge(self, x: f32, y: f32) -> Option<ResizeDirection> {
        use ResizeDirection::*;
        let (border, corner) = (BORDER * self.scale, CORNER * self.scale);
        let (right, bottom) = (self.width - x, self.height - y);
        if x >= border && y >= border && right > border && bottom > border {
            return None;
        }
        Some(
            match (x < corner, right <= corner, y < corner, bottom <= corner) {
                (true, _, true, _) => NorthWest,
                (_, true, true, _) => NorthEast,
                (true, _, _, true) => SouthWest,
                (_, true, _, true) => SouthEast,
                (true, ..) => West,
                (_, true, ..) => East,
                (_, _, true, _) => North,
                _ => South,
            },
        )
    }

    /// The strip until the first layout, so that it works from the first frame.
    pub fn first_strip(self, buttons: bool, on_left: bool) -> StripLayout {
        let height = (STRIP_HEIGHT * self.scale).round();
        let width = (BUTTON_WIDTH * self.scale).round();
        // From the end of the strip inwards.
        let order = [
            StripButton::Close,
            StripButton::Maximize,
            StripButton::Minimize,
        ];
        let place = |(index, button)| {
            let index = index as f32;
            let rect = StripRect {
                x: if on_left {
                    index * width
                } else {
                    self.width - (index + 1.0) * width
                },
                y: 0.0,
                width,
                height,
            };
            (button, rect)
        };
        StripLayout {
            height,
            buttons: if buttons {
                order.into_iter().enumerate().map(place).collect()
            } else {
                Vec::new()
            },
            interactive: Vec::new(),
        }
    }
}
