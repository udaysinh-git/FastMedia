//! Cuts a part out of a picture, which can be turned by a few degrees.

use fm_core::{Alpha, DecodeError, Orientation, PixelBuf, Size};

/// The part that stays, in pixels of the upright picture. The middle of the picture is at 0.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Crop {
    pub left: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64,
    /// Radians, clockwise. The picture turns around its middle, the part does not turn with it.
    pub angle: f64,
}

impl Crop {
    pub fn all(picture: Size) -> Self {
        let (width, height) = (f64::from(picture.width), f64::from(picture.height));
        Self {
            left: -width / 2.0,
            top: -height / 2.0,
            width,
            height,
            angle: 0.0,
        }
    }

    /// Of the file that comes out.
    pub fn size(&self) -> Size {
        let whole = |side: f64| (side.round() as u32).max(1);
        Size::new(whole(self.width), whole(self.height))
    }

    /// Where a point of the part lies in the picture before the small turn.
    fn back(&self, x: f64, y: f64) -> [f64; 2] {
        let (sin, cos) = self.angle.sin_cos();
        [x * cos + y * sin, y * cos - x * sin]
    }

    /// Whether no corner lies outside the picture.
    pub fn is_inside(&self, picture: Size) -> bool {
        const NEARLY: f64 = 0.01;
        let half = [picture.width, picture.height].map(|side| f64::from(side) / 2.0 + NEARLY);
        let (right, bottom) = (self.left + self.width, self.top + self.height);
        let corners = [
            (self.left, self.top),
            (right, self.top),
            (self.left, bottom),
            (right, bottom),
        ];
        corners.into_iter().all(|(x, y)| {
            let [x, y] = self.back(x, y);
            x.abs() <= half[0] && y.abs() <= half[1]
        })
    }

    /// The same part after the whole picture was turned or flipped.
    pub fn turned(&self, turn: Orientation) -> Self {
        let new = |x: f64, y: f64| match turn {
            Orientation::Normal => (x, y),
            Orientation::FlipH => (-x, y),
            Orientation::Rotate180 => (-x, -y),
            Orientation::FlipV => (x, -y),
            Orientation::Transpose => (y, x),
            Orientation::Rotate90 => (-y, x),
            Orientation::Transverse => (-y, -x),
            Orientation::Rotate270 => (y, -x),
        };
        let a = new(self.left, self.top);
        let b = new(self.left + self.width, self.top + self.height);
        let is_flip = matches!(
            turn,
            Orientation::FlipH
                | Orientation::FlipV
                | Orientation::Transpose
                | Orientation::Transverse
        );
        Self {
            left: a.0.min(b.0),
            top: a.1.min(b.1),
            width: (a.0 - b.0).abs(),
            height: (a.1 - b.1).abs(),
            angle: if is_flip { -self.angle } else { self.angle },
        }
    }

    /// The first column and row of a part that is not turned, and its size.
    pub(super) fn pixels(&self, picture: Size) -> ([u32; 2], Size) {
        let own = self.size();
        let size = Size::new(own.width.min(picture.width), own.height.min(picture.height));
        let first = |start: f64, side: u32, part: u32| {
            let start = (start + f64::from(side) / 2.0).round().max(0.0) as u32;
            start.min(side - part)
        };
        (
            [
                first(self.left, picture.width, size.width),
                first(self.top, picture.height, size.height),
            ],
            size,
        )
    }
}

/// `pixels` are upright, with 8 bits for each of 4 channels.
pub(super) fn cut(pixels: &PixelBuf, crop: &Crop) -> Result<PixelBuf, DecodeError> {
    let picture = pixels.size();
    let is_turned = crop.angle != 0.0;
    let is_opaque = pixels.alpha == Alpha::Opaque;
    let ([left, top], size) = crop.pixels(picture);
    let size = if is_turned { crop.size() } else { size };
    let mut out = PixelBuf::new(pixels.format, size, pixels.alpha)?;
    out.color = pixels.color.clone();
    out.color_assumed = pixels.color_assumed;
    let (from, _) = pixels.bytes().as_chunks::<4>();
    let across = picture.width as usize;
    let (to, _) = out.bytes_mut().as_chunks_mut::<4>();
    for (y, row) in to.chunks_exact_mut(size.width as usize).enumerate() {
        if !is_turned {
            let start = (top as usize + y) * across + left as usize;
            row.copy_from_slice(&from[start..start + row.len()]);
            continue;
        }
        for (x, to) in row.iter_mut().enumerate() {
            let [x, y] = crop.back(crop.left + x as f64 + 0.5, crop.top + y as f64 + 0.5);
            let color = between(
                from,
                picture,
                x + f64::from(picture.width) / 2.0 - 0.5,
                y + f64::from(picture.height) / 2.0 - 0.5,
                is_opaque,
            );
            *to = color;
        }
    }
    Ok(out)
}

/// The colour at a place between four pixels.
fn between(from: &[[u8; 4]], size: Size, x: f64, y: f64, is_opaque: bool) -> [u8; 4] {
    let (right, bottom) = (size.width as usize - 1, size.height as usize - 1);
    let at = |x: f64, y: f64| {
        let column = (x.max(0.0) as usize).min(right);
        let row = (y.max(0.0) as usize).min(bottom);
        let mut color = from[row * (right + 1) + column];
        if is_opaque {
            color[3] = 255;
        }
        color
    };
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let parts = [
        (at(x0, y0), (1.0 - fx) * (1.0 - fy)),
        (at(x0 + 1.0, y0), fx * (1.0 - fy)),
        (at(x0, y0 + 1.0), (1.0 - fx) * fy),
        (at(x0 + 1.0, y0 + 1.0), fx * fy),
    ];
    // The colour of a transparent pixel does not count.
    let alpha: f64 = parts.iter().map(|(p, share)| f64::from(p[3]) * share).sum();
    std::array::from_fn(|channel| {
        if channel == 3 {
            return alpha.round() as u8;
        }
        let sum = parts
            .iter()
            .map(|(p, share)| f64::from(p[channel]) * f64::from(p[3]) * share);
        (sum.sum::<f64>() / alpha.max(1e-6)).round() as u8
    })
}

#[cfg(test)]
mod tests {
    use fm_core::PixelFormat;

    use super::*;

    #[test]
    fn a_part_is_cut_out_and_follows_a_turn() {
        let size = Size::new(6, 4);
        let mut pixels = PixelBuf::new(PixelFormat::Rgba8, size, Alpha::Straight).unwrap();
        for (index, pixel) in pixels
            .bytes_mut()
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .enumerate()
        {
            *pixel = [index as u8 * 10, 0, 0, 255];
        }
        // Two columns and one row, from column 1 and row 2.
        let crop = Crop {
            left: -2.0,
            top: 0.0,
            width: 2.0,
            height: 1.0,
            angle: 0.0,
        };
        let red =
            |pixels: &PixelBuf| -> Vec<u8> { pixels.bytes().iter().copied().step_by(4).collect() };
        assert_eq!(red(&cut(&pixels, &crop).unwrap()), [130, 140]);
        for value in 1..=8 {
            let turn = Orientation::from_exif(value);
            let whole = fm_decode::turned(cut(&pixels, &Crop::all(size)).unwrap(), turn).unwrap();
            let part = fm_decode::turned(cut(&pixels, &crop).unwrap(), turn).unwrap();
            let same = cut(&whole, &crop.turned(turn)).unwrap();
            assert_eq!(same.bytes(), part.bytes(), "{turn:?}");
        }
        let tilted = Crop { angle: 0.3, ..crop };
        assert!(tilted.is_inside(size));
        assert_eq!(cut(&pixels, &tilted).unwrap().size(), Size::new(2, 1));
        assert!(
            !Crop {
                angle: 0.3,
                ..Crop::all(size)
            }
            .is_inside(size)
        );
    }
}
