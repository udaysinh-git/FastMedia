//! Windows: subclassed window with an own title strip, snap layouts and resize borders.
//!
//! M1.11 fills this folder. Until then the window keeps the frame of the system.

use winit::window::{Window, WindowAttributes};

use crate::{EventSink, FrameError, MenuItem, StripLayout, WindowFrame};

pub fn install(_: &EventSink) -> Result<(), FrameError> {
    Ok(())
}

pub fn window_attributes(attributes: WindowAttributes, _: Option<String>) -> WindowAttributes {
    attributes
}

pub fn attach_frame(_: &Window, _: &EventSink) -> Result<Box<dyn WindowFrame>, FrameError> {
    Ok(Box::new(SystemFrame))
}

pub fn set_menu(_: &[MenuItem]) {}

struct SystemFrame;

impl WindowFrame for SystemFrame {
    fn set_strip(&mut self, _: &StripLayout) {}

    fn set_dark(&mut self, _: bool) {}

    fn draws_buttons(&self) -> bool {
        false
    }
}
