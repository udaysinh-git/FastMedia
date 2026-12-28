use fast_image_resize::images::{TypedImage, TypedImageRef};
use fast_image_resize::{FilterType, ResizeAlg, ResizeOptions, Resizer};
use fm_core::{AllocError, DecodeCtx, DecodeError, FormatId, PixelBuf, Size};

use crate::linear::{BoxFilter, ByteFilter, Linear, Pixel, zeroed};

/// Rows of the result that are computed at once. Each band reads some rows of its neighbours again
/// and starts with new weights, so more are faster, but they need more memory.
const BAND: u32 = 32;
const NARROW_BAND: u32 = 128;
/// Pixels across of the widest result that takes the larger bands.
const NARROW: u32 = 1024;

/// The filter reaches over this many pixels of the result on each side.
const REACH: f64 = 3.0;

/// Reduces a picture to `size` with a Lanczos3 filter in linear light. `size` is in stored
/// orientation, like `pixels`. Runs on the calling thread and checks `ctx` once per band.
///
/// The result has straight alpha and the same colour information as `pixels`. Every curve but a
/// linear one is taken for the one of sRGB.
pub fn resize(pixels: &PixelBuf, size: Size, ctx: &DecodeCtx) -> Result<PixelBuf, DecodeError> {
    ctx.check()?;
    let unsupported = |detail: String| DecodeError::unsupported(FormatId::Unknown, detail);
    let stored = pixels.size();
    if stored.is_empty() || size.is_empty() {
        return Err(unsupported("a picture without pixels".into()));
    }
    let linear = Linear::new(pixels.format, pixels.alpha, &pixels.color)
        .ok_or_else(|| unsupported(format!("resizing of {:?} pixels", pixels.format)))?;
    ctx.limits.check_output(pixels.format.bytes(size))?;
    let mut out = PixelBuf::new(pixels.format, size, pixels.alpha)?;
    out.color = pixels.color.clone();
    out.color_assumed = pixels.color_assumed;
    let stride = out.stride as usize;
    if size == stored {
        for (y, row) in (0..).zip(out.bytes_mut().chunks_exact_mut(stride)) {
            row.copy_from_slice(pixels.row(y));
        }
        return Ok(out);
    }

    let mut rows = LinearRows::new(pixels, size, linear)?;
    let (from_size, exact) = (rows.size, rows.exact);
    let scale = exact.1 / f64::from(size.height);
    let reach = REACH * scale.max(1.0);
    let options = ResizeOptions::new()
        .resize_alg(ResizeAlg::Convolution(FilterType::Lanczos3))
        // The pixels are premultiplied already.
        .use_alpha(false);
    let mut resizer = Resizer::new();
    let most = if size.width <= NARROW {
        NARROW_BAND
    } else {
        BAND
    };
    let mut band = zeroed::<Pixel>(size.width as usize * most.min(size.height) as usize)?;
    for first in (0..size.height).step_by(most as usize) {
        ctx.check()?;
        let count = most.min(size.height - first);
        let (top, bottom) = (f64::from(first) * scale, f64::from(first + count) * scale);
        // One row more on each side, so that rounding never cuts off the filter.
        let start = (top - reach - 1.0).max(0.0) as u32;
        let end = ((bottom + reach).ceil() as u32 + 1).min(from_size.height);
        let window = rows.window(start, end)?;

        let band = &mut band[..size.width as usize * count as usize];
        let from = TypedImageRef::new(from_size.width, end - start, window);
        let from = from.map_err(|e| DecodeError::damaged(e.to_string()))?;
        let to = TypedImage::from_pixels_slice(size.width, count, band);
        let mut to = to.map_err(|e| DecodeError::damaged(e.to_string()))?;
        let top = top - f64::from(start);
        let height = (bottom - f64::from(first) * scale).min(f64::from(end - start) - top);
        let options = options.crop(0.0, top, exact.0, height);
        resizer
            .resize_typed(&from, &mut to, &options)
            .map_err(|e| DecodeError::damaged(e.to_string()))?;

        let out = &mut out.bytes_mut()[first as usize * stride..][..count as usize * stride];
        let band = band.chunks_exact(size.width as usize);
        for (row, out) in band.zip(out.chunks_exact_mut(stride)) {
            rows.linear.encode(row, out);
        }
    }
    Ok(out)
}

/// The source in linear light. Pictures that are much too large are first averaged in blocks,
/// which keeps the window small and is hardly visible after the filter.
struct LinearRows<'a> {
    pixels: &'a PixelBuf,
    linear: Linear,
    factor: [u32; 2],
    filter: BoxFilter,
    /// Takes the place of `filter` for pictures with 8 bits.
    bytes: Option<ByteFilter>,
    row: Vec<Pixel>,
    /// Size after the averaging.
    size: Size,
    /// The same without rounding, since the last block can be incomplete.
    exact: (f64, f64),
    /// Rows from `start` on.
    window: Vec<Pixel>,
    start: u32,
}

impl<'a> LinearRows<'a> {
    fn new(pixels: &'a PixelBuf, size: Size, linear: Linear) -> Result<Self, AllocError> {
        let Size { width, height } = pixels.size();
        let factor = [
            (width / size.width / 2).max(1),
            (height / size.height / 2).max(1),
        ];
        let bytes = ByteFilter::new(&linear, [width, height], factor)?;
        Ok(Self {
            pixels,
            linear,
            bytes,
            factor,
            filter: BoxFilter::new(width, height, factor)?,
            row: zeroed(width as usize)?,
            size: Size::new(width.div_ceil(factor[0]), height.div_ceil(factor[1])),
            exact: (
                f64::from(width) / f64::from(factor[0]),
                f64::from(height) / f64::from(factor[1]),
            ),
            window: Vec::new(),
            start: 0,
        })
    }

    /// Rows `start` to `end`. Both only grow from call to call.
    fn window(&mut self, start: u32, end: u32) -> Result<&[Pixel], AllocError> {
        let width = self.size.width as usize;
        let have = self.start + (self.window.len() / width) as u32;
        let old = (start.min(have) - self.start) as usize * width;
        self.window.drain(..old);
        self.start = start;
        let missing = end.saturating_sub(have.max(start)) as usize * width;
        self.window.try_reserve(missing).map_err(|_| AllocError {
            bytes: (missing * size_of::<Pixel>()) as u64,
        })?;
        if self.factor == [1, 1] {
            for y in have.max(start)..end {
                let at = self.window.len();
                self.window.resize(at + width, Pixel::default());
                self.linear
                    .decode(self.pixels.row(y), &mut self.window[at..]);
            }
            return Ok(&self.window);
        }
        for y in have.max(start)..end {
            let first = y * self.factor[1];
            for y in first..(first + self.factor[1]).min(self.pixels.height) {
                let row = if let Some(filter) = &mut self.bytes {
                    filter.add(y, self.pixels.row(y))
                } else {
                    self.linear.decode(self.pixels.row(y), &mut self.row);
                    self.filter.add(y, &self.row)
                };
                if let Some(row) = row {
                    self.window.extend_from_slice(row);
                }
            }
        }
        Ok(&self.window)
    }
}

#[cfg(test)]
mod tests {
    use fm_core::{Alpha, Cancel, ColorInfo, Limits, PixelFormat};

    use super::*;

    fn picture(size: Size, alpha: Alpha, pixel: impl Fn(u32, u32) -> [u8; 4]) -> PixelBuf {
        let mut pixels = PixelBuf::new(PixelFormat::Rgba8, size, alpha).unwrap();
        for (i, out) in (0..).zip(pixels.bytes_mut().as_chunks_mut().0) {
            *out = pixel(i % size.width, i / size.width);
        }
        pixels
    }

    fn shrink(pixels: &PixelBuf, size: Size) -> PixelBuf {
        let (cancel, limits) = (Cancel::new(), Limits::for_open());
        resize(pixels, size, &DecodeCtx::new(&cancel, &limits)).unwrap()
    }

    #[test]
    fn one_colour_stays_one_colour() {
        for stored in [Size::new(1000, 777), Size::new(131, 90), Size::new(3, 5000)] {
            let pixels = picture(stored, Alpha::Straight, |_, _| [200, 100, 7, 128]);
            for size in [Size::new(100, 78), Size::new(1, 1), Size::new(3, 200)] {
                let small = shrink(&pixels, size);
                assert_eq!(small.size(), size);
                for pixel in small.bytes().as_chunks::<4>().0 {
                    let far = pixel
                        .iter()
                        .zip([200_u8, 100, 7, 128])
                        .any(|(a, b)| a.abs_diff(b) > 1);
                    assert!(!far, "{stored:?} to {size:?} gave {pixel:?}");
                }
            }
        }
    }

    /// The bands and the averaging must not show, so a smooth ramp stays smooth.
    #[test]
    fn a_ramp_stays_a_ramp() {
        for height in [400, 3000] {
            let ramp = |y: u32| 50.0 + 150.0 * (y as f32 + 0.5) / height as f32;
            let pixels = picture(Size::new(40, height), Alpha::Opaque, |_, y| {
                let value = ramp(y).round() as u8;
                [value, value, value, 255]
            });
            let small = shrink(&pixels, Size::new(20, 100));
            for y in 4..96 {
                let expected = 50.0 + 150.0 * (y as f32 + 0.5) / 100.0;
                let found = f32::from(small.row(y)[0]);
                assert!(
                    (found - expected).abs() <= 1.5,
                    "row {y} of {height}: {found}"
                );
            }
        }
    }

    #[test]
    fn light_is_averaged_and_not_code_values() {
        let checks = picture(Size::new(200, 200), Alpha::Opaque, |x, y| {
            let value = if (x + y) % 2 == 0 { 255 } else { 0 };
            [value, value, value, 255]
        });
        let middle = shrink(&checks, Size::new(20, 20)).row(10)[40];
        assert!(
            middle.abs_diff(188) <= 2,
            "half the light is 188, not {middle}"
        );
    }

    #[test]
    fn other_formats_and_equal_sizes() {
        let mut gray =
            PixelBuf::new(PixelFormat::Gray16, Size::new(64, 64), Alpha::Opaque).unwrap();
        gray.color = ColorInfo::DisplayP3;
        gray.color_assumed = false;
        for sample in gray.bytes_mut().as_chunks_mut().0 {
            *sample = 30_000_u16.to_ne_bytes();
        }
        let small = shrink(&gray, Size::new(9, 9));
        assert_eq!(small.format, PixelFormat::Gray16);
        assert_eq!(small.color, ColorInfo::DisplayP3);
        for sample in small.bytes().as_chunks().0 {
            assert!(u16::from_ne_bytes(*sample).abs_diff(30_000) <= 8);
        }
        let same = shrink(&gray, gray.size());
        assert_eq!(same.bytes(), gray.bytes());

        let (cancel, limits) = (Cancel::new(), Limits::for_open());
        let ctx = DecodeCtx::new(&cancel, &limits);
        let blocks = PixelBuf::new(PixelFormat::Bc1, Size::new(8, 8), Alpha::Opaque).unwrap();
        assert!(resize(&blocks, Size::new(4, 4), &ctx).is_err());
        assert!(resize(&gray, Size::new(0, 4), &ctx).is_err());
        cancel.cancel();
        let stopped = resize(&gray, Size::new(9, 9), &ctx);
        assert!(matches!(stopped, Err(DecodeError::Cancelled)));
    }
}
