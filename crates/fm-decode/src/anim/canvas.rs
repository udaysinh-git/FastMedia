use fm_core::{Alpha, DecodeError, ImageInfo, PixelBuf, PixelFormat, Rect, Size};

use crate::linear::zeroed;

/// What happens to the area of a frame before the next one is drawn.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub enum Dispose {
    #[default]
    Keep,
    Clear,
    /// Back to what was there before the frame.
    Restore,
}

/// Puts frames that cover a part of the picture on top of each other. RGBA with 8 bits and straight
/// alpha.
pub struct Canvas {
    size: Size,
    pixels: Vec<[u8; 4]>,
    /// The pixels before the last frame, only for [`Dispose::Restore`].
    before: Vec<[u8; 4]>,
    last: (Rect, Dispose),
}

const NOTHING: Rect = Rect {
    x: 0,
    y: 0,
    width: 0,
    height: 0,
};

impl Canvas {
    pub fn new(size: Size) -> Result<Self, DecodeError> {
        Ok(Self {
            size,
            pixels: zeroed(size.pixels() as usize)?,
            before: Vec::new(),
            last: (NOTHING, Dispose::Keep),
        })
    }

    pub fn clear(&mut self) {
        self.pixels.fill([0; 4]);
        self.last = (NOTHING, Dispose::Keep);
    }

    /// Ends the last frame and starts one for `area`, which may lie outside of the picture.
    pub fn begin(&mut self, area: Rect, dispose: Dispose) -> Result<(), DecodeError> {
        let (old, action) = std::mem::replace(&mut self.last, (area, dispose));
        match action {
            Dispose::Keep => {}
            Dispose::Clear => {
                for y in 0..old.height {
                    self.row(old, y).fill([0; 4]);
                }
            }
            Dispose::Restore => self.pixels.copy_from_slice(&self.before),
        }
        if dispose == Dispose::Restore {
            if self.before.is_empty() {
                self.before = zeroed(self.pixels.len())?;
            }
            self.before.copy_from_slice(&self.pixels);
        }
        Ok(())
    }

    /// The part of row `y` of `area` that lies inside the picture.
    pub fn row(&mut self, area: Rect, y: u32) -> &mut [[u8; 4]] {
        let y = u64::from(area.y) + u64::from(y);
        if y >= self.size.height.into() || area.x >= self.size.width {
            return &mut [];
        }
        let start = y as usize * self.size.width as usize;
        let end = area.x.saturating_add(area.width).min(self.size.width);
        &mut self.pixels[start + area.x as usize..start + end as usize]
    }

    /// A copy with the colours of `info`.
    pub fn picture(&self, info: &ImageInfo) -> Result<PixelBuf, DecodeError> {
        let mut pixels = PixelBuf::new(PixelFormat::Rgba8, self.size, Alpha::Straight)?;
        pixels.color = info.color.clone();
        pixels.color_assumed = info.color_assumed;
        pixels
            .bytes_mut()
            .copy_from_slice(self.pixels.as_flattened());
        Ok(pixels)
    }
}

/// `top` over `below`, in the values of the file as browsers do it.
pub fn over(below: &mut [u8; 4], top: [u8; 4]) {
    match top[3] {
        0 => {}
        255 => *below = top,
        alpha => {
            let (a, b) = (u32::from(alpha), u32::from(below[3]));
            // Shares of the two colours, as fractions of 255 * 255.
            let (a, b) = (a * 255, b * (255 - a));
            let mix = |new: u8, old: u8| {
                ((u32::from(new) * a + u32::from(old) * b + (a + b) / 2) / (a + b)) as u8
            };
            *below = [
                mix(top[0], below[0]),
                mix(top[1], below[1]),
                mix(top[2], below[2]),
                ((a + b + 127) / 255) as u8,
            ];
        }
    }
}
