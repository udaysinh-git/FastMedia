use std::num::NonZeroU32;
use std::sync::Arc;

use winit::window::Window;

use crate::present::{Frame, PresentError, Presented, Presenter};
use crate::redraw::Dirty;

/// Shows a generated picture without a GPU. M0.6 replaces it with `fm-gpu` and removes it together
/// with the `softbuffer` dependency.
#[derive(Default)]
pub struct StandIn {
    surface: Option<softbuffer::Surface<Arc<Window>, Arc<Window>>>,
    polled: bool,
}

impl Presenter for StandIn {
    fn attach(&mut self, window: Arc<Window>) -> Result<(), PresentError> {
        let context = softbuffer::Context::new(window.clone()).map_err(text)?;
        self.surface = Some(softbuffer::Surface::new(&context, window).map_err(text)?);
        Ok(())
    }

    fn poll(&mut self) -> Result<Dirty, PresentError> {
        let first = !std::mem::replace(&mut self.polled, true);
        Ok(if first { Dirty::MEDIA } else { Dirty::empty() })
    }

    fn present(&mut self, frame: &Frame) -> Result<Presented, PresentError> {
        let size = (
            NonZeroU32::new(frame.size.width),
            NonZeroU32::new(frame.size.height),
        );
        let (Some(surface), (Some(width), Some(height))) = (&mut self.surface, size) else {
            return Ok(Presented::NotReady);
        };
        surface.resize(width, height).map_err(text)?;
        let window = surface.window().clone();
        let mut buffer = surface.buffer_mut().map_err(text)?;
        draw(
            &mut buffer,
            frame.size.width,
            frame.size.height,
            frame.canvas,
        );
        window.pre_present_notify();
        buffer.present().map_err(text)?;
        Ok(Presented::Picture)
    }
}

/// `SoftBufferError` is not `Send`.
fn text(error: softbuffer::SoftBufferError) -> PresentError {
    error.to_string().into()
}

/// A 3:2 gradient, centred and fitted, on the canvas colour. Pixels are `0x00RRGGBB`.
fn draw(pixels: &mut [u32], width: u32, height: u32, [r, g, b]: [u8; 3]) {
    pixels.fill(u32::from_be_bytes([0, r, g, b]));
    let (w, h) = if u64::from(width) * 2 > u64::from(height) * 3 {
        (height / 2 * 3, height)
    } else {
        (width, width / 3 * 2)
    };
    let (left, top) = ((width - w) / 2, (height - h) / 2);
    let level = |at: u32, of: u32| (u64::from(at) * 255 / u64::from(of)) as u8;
    let rows = pixels
        .chunks_exact_mut(width as usize)
        .skip(top as usize)
        .take(h as usize);
    for (y, row) in (0..).zip(rows) {
        for (x, pixel) in (0..).zip(&mut row[left as usize..(left + w) as usize]) {
            *pixel = u32::from_be_bytes([0, level(x, w), level(y, h), 128]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_picture_is_centred_on_the_canvas() {
        let mut pixels = vec![0; 100 * 40];
        draw(&mut pixels, 100, 40, [0x18; 3]);
        let row = &pixels[..100];
        assert_eq!(row[19], 0x0018_1818);
        assert_eq!(row[20], 0x0000_0080);
        assert_ne!(row[79], 0x0018_1818);
        assert_eq!(row[80], 0x0018_1818);
    }

    #[test]
    fn small_windows_do_not_panic() {
        for (width, height) in [(1, 1), (1, 50), (50, 1), (2, 3)] {
            draw(
                &mut vec![0; (width * height) as usize],
                width,
                height,
                [0; 3],
            );
        }
    }
}
