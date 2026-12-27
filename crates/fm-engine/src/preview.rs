//! Previews in files are often letterboxed or left over from before a crop. The first picture on
//! screen must already have its final shape.

use std::sync::Arc;

use fm_core::{Decoded, PixelBuf, PixelFormat, Size};

/// Channel values up to this count as black. JPEG leaves noise in bars.
const BLACK: u8 = 24;

/// The preview with its black bars cut off, or `None` when it shows another picture.
pub fn matching(mut preview: Decoded) -> Option<Decoded> {
    let stored = preview.base.size();
    let full = preview.orientation.apply(preview.full_size);
    if same_shape(stored, full) {
        return Some(preview);
    }
    if preview.base.format != PixelFormat::Rgba8 {
        return None;
    }
    let inner = without_bars(&preview.base);
    // One line of a bar can be brighter through the blocks of JPEG.
    let cut = expected(stored, full);
    if inner.long_edge() == 0 || !close(inner, cut) {
        return None;
    }
    preview.base = Arc::new(centre(&preview.base, cut)?);
    Some(preview)
}

fn same_shape(a: Size, b: Size) -> bool {
    if a.is_empty() || b.is_empty() {
        return false;
    }
    let [a, b] = [a, b].map(|size| f64::from(size.width) / f64::from(size.height));
    (a / b - 1.0).abs() <= 0.02
}

/// The largest area of `stored` with the shape of `full`.
fn expected(stored: Size, full: Size) -> Size {
    let scale = (f64::from(stored.width) / f64::from(full.width.max(1)))
        .min(f64::from(stored.height) / f64::from(full.height.max(1)));
    let side = |value: u32, most: u32| ((f64::from(value) * scale).round() as u32).clamp(1, most);
    Size::new(
        side(full.width, stored.width),
        side(full.height, stored.height),
    )
}

fn close(a: Size, b: Size) -> bool {
    a.width.abs_diff(b.width) <= 4 && a.height.abs_diff(b.height) <= 4
}

/// The size left after cutting black rows and columns of the same number from opposite sides.
/// Empty when the sides differ by more than two lines.
fn without_bars(pixels: &PixelBuf) -> Size {
    let (width, height) = (pixels.width, pixels.height);
    let black = |x: u32, y: u32| {
        let at = x as usize * 4;
        pixels.row(y)[at..at + 3].iter().all(|v| *v <= BLACK)
    };
    let row = |y: &u32| (0..width).all(|x| black(x, *y));
    let column = |x: &u32| (0..height).all(|y| black(*x, y));
    let top = (0..height).take_while(row).count() as u32;
    let bottom = (0..height).rev().take_while(row).count() as u32;
    let left = (0..width).take_while(column).count() as u32;
    let right = (0..width).rev().take_while(column).count() as u32;
    if top.abs_diff(bottom) > 2 || left.abs_diff(right) > 2 {
        return Size::default();
    }
    Size::new(
        width.saturating_sub(left + right),
        height.saturating_sub(top + bottom),
    )
}

fn centre(from: &PixelBuf, size: Size) -> Option<PixelBuf> {
    let mut to = PixelBuf::new(from.format, size, from.alpha).ok()?;
    to.color = from.color.clone();
    to.color_assumed = from.color_assumed;
    let left = (from.width - size.width) as usize / 2 * 4;
    let top = (from.height - size.height) / 2;
    let bytes = size.width as usize * 4;
    for (y, row) in (top..).zip(to.bytes_mut().chunks_exact_mut(bytes)) {
        row.copy_from_slice(&from.row(y)[left..left + bytes]);
    }
    Some(to)
}

#[cfg(test)]
mod tests {
    use fm_core::{Alpha, Orientation, Quality};

    use super::*;

    /// A preview of 160 x 120 that is white between the rows `top` and `bottom`.
    fn preview(top: u32, bottom: u32, full: Size) -> Decoded {
        let size = Size::new(160, 120);
        let mut pixels = PixelBuf::new(PixelFormat::Rgba8, size, Alpha::Opaque).unwrap();
        let rows = pixels.bytes_mut().as_chunks_mut::<640>().0;
        for row in rows.iter_mut().take(bottom as usize).skip(top as usize) {
            row.fill(255);
        }
        Decoded {
            base: Arc::new(pixels),
            gain_map: None,
            second_eye: None,
            orientation: Orientation::Normal,
            full_size: full,
            quality: Quality::Preview,
        }
    }

    #[test]
    fn a_preview_of_the_same_shape_stays() {
        let kept = matching(preview(0, 120, Size::new(4000, 3000))).unwrap();
        assert_eq!(kept.base.size(), Size::new(160, 120));
    }

    #[test]
    fn bars_are_cut_off() {
        // 160 x 107 is the shape of 3:2 inside 4:3.
        let cut = matching(preview(7, 113, Size::new(6000, 4000))).unwrap();
        assert_eq!(cut.base.size(), Size::new(160, 107));
        assert!(cut.base.row(50).iter().all(|v| *v == 255));
    }

    #[test]
    fn a_preview_of_another_picture_is_dropped() {
        assert!(matching(preview(0, 120, Size::new(6000, 4000))).is_none());
        assert!(matching(preview(0, 106, Size::new(6000, 4000))).is_none());
        assert!(matching(preview(0, 0, Size::new(6000, 4000))).is_none());
    }

    #[test]
    fn the_shape_is_compared_before_the_turn() {
        let mut turned = preview(0, 120, Size::new(3000, 4000));
        turned.orientation = Orientation::Rotate90;
        assert!(matching(turned).is_some());
    }
}
