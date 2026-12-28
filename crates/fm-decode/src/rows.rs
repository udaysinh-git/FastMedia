//! The part that all decoders share which produce rows of pixels.

use std::sync::Arc;

use bytes::Bytes;
use fm_core::{
    ColorInfo, DecodeCtx, DecodeError, DecodeReq, Decoded, FormatId, ImageInfo, ImageReader,
    PixelBuf, PixelFormat, PixelStorage, Quality, Size, Target,
};

use crate::linear::{BoxFilter, ByteFilter, Linear, Pixel, zeroed};

/// Every GPU takes textures up to this side. Larger pictures are reduced for `Target::Fit`.
const WHOLE_SIDE: u32 = 8192;

/// How a decoder delivers its rows.
#[derive(Copy, Clone)]
pub struct Shape {
    pub format: PixelFormat,
    /// The file starts with the last row.
    pub bottom_up: bool,
    /// Memory for the whole decode apart from the result.
    pub working_bytes: u64,
}

impl Shape {
    pub fn new(format: PixelFormat) -> Self {
        Self {
            format,
            bottom_up: false,
            working_bytes: 0,
        }
    }
}

/// Collects the rows that `read` writes. `read` gets the number of the row, counted from the top,
/// and is called in the order in which the file stores them.
///
/// `Target::Fit` reduces pictures that are too large for a texture or for the limits by a whole
/// number and gives all others in full. For a thumbnail every picture is reduced.
pub fn decode_rows(
    info: &ImageInfo,
    shape: Shape,
    target: Target,
    ctx: &DecodeCtx,
    mut read: impl FnMut(u32, &mut [u8]) -> Result<(), DecodeError>,
) -> Result<Decoded, DecodeError> {
    ctx.check()?;
    let Shape {
        format,
        bottom_up,
        working_bytes,
    } = shape;
    let (stored, row_bytes) = (info.size, format.row_bytes(info.size.width));
    if stored.is_empty() {
        return Err(DecodeError::damaged("the picture has no pixels"));
    }
    let factor = reduction(info, shape, target, ctx)?;
    let linear = Linear::new(format, info.alpha, &info.color).filter(|_| factor > 1);
    let factor = if linear.is_some() { factor } else { 1 };
    let factors = [factor.min(stored.width), factor.min(stored.height)];
    let size = Size::new(
        stored.width.div_ceil(factors[0]),
        stored.height.div_ceil(factors[1]),
    );
    let mut needed = format.bytes(size).saturating_add(working_bytes);
    if linear.is_some() {
        needed = needed.saturating_add(row_bytes + u64::from(stored.width) * 32);
    }
    ctx.limits.check_output(needed)?;

    let mut pixels = PixelBuf::new(format, size, info.alpha)?;
    pixels.color = info.color.clone();
    pixels.color_assumed = info.color_assumed;
    let stride = pixels.stride as usize;
    let mut reducer = match linear {
        Some(linear) => Some(Reducer {
            bytes: ByteFilter::new(&linear, [stored.width, stored.height], factors)?,
            linear,
            filter: BoxFilter::new(stored.width, stored.height, factors)?,
            row: PixelStorage::zeroed(row_bytes)?,
            pixels: zeroed(stored.width as usize)?,
        }),
        None => None,
    };

    let mut result = Ok(());
    let mut finished = 0;
    for index in 0..stored.height {
        ctx.check()?;
        let y = if bottom_up {
            stored.height - 1 - index
        } else {
            index
        };
        let out = &mut pixels.bytes_mut()[(y / factors[1]) as usize * stride..][..stride];
        result = match &mut reducer {
            Some(reducer) => reducer.add(y, out, &mut read),
            None => read(y, out),
        };
        if result.is_err() {
            break;
        }
        finished += 1;
    }

    let decoded = decoded(pixels, info, factor > 1);
    match result {
        Ok(()) => Ok(decoded),
        Err(DecodeError::Damaged { detail, .. }) => Err(DecodeError::Damaged {
            detail,
            partial: (finished > 0).then(|| Box::new(decoded)),
        }),
        Err(e) => Err(e),
    }
}

struct Reducer {
    linear: Linear,
    /// Takes the place of `filter` for pictures with 8 bits.
    bytes: Option<ByteFilter>,
    filter: BoxFilter,
    row: PixelStorage,
    pixels: Vec<Pixel>,
}

impl Reducer {
    fn add(
        &mut self,
        y: u32,
        out: &mut [u8],
        read: &mut impl FnMut(u32, &mut [u8]) -> Result<(), DecodeError>,
    ) -> Result<(), DecodeError> {
        read(y, self.row.as_mut_slice())?;
        let row = if let Some(filter) = &mut self.bytes {
            filter.add(y, self.row.as_slice())
        } else {
            self.linear.decode(self.row.as_slice(), &mut self.pixels);
            self.filter.add(y, &self.pixels)
        };
        if let Some(row) = row {
            self.linear.encode(row, out);
        }
        Ok(())
    }
}

/// By how much `decode_rows` reduces the picture, 1 for not at all.
fn reduction(
    info: &ImageInfo,
    shape: Shape,
    target: Target,
    ctx: &DecodeCtx,
) -> Result<u32, DecodeError> {
    let size = info.size;
    let area = match target {
        Target::Full => return Ok(1),
        Target::Fit { width, height } => info.orientation.apply(Size::new(width, height)),
        Target::Region { .. } => return Err(no_regions(info.format)),
    };
    let needed = shape.format.bytes(size).saturating_add(shape.working_bytes);
    let is_small = size.long_edge() <= WHOLE_SIDE && needed <= ctx.limits.max_output_bytes;
    if is_small && !ctx.limits.thumbnail {
        return Ok(1);
    }
    // The axis that touches the area decides, and rounding down keeps the result large enough.
    let across = size.width / area.width.max(1);
    let down = size.height / area.height.max(1);
    Ok(across.max(down).max(1))
}

pub fn no_regions(format: FormatId) -> DecodeError {
    DecodeError::unsupported(format, "decoding of a region")
}

/// Finishes a picture that was decoded in one piece.
pub fn decode_whole(
    pixels: PixelBuf,
    info: &ImageInfo,
    target: Target,
    ctx: &DecodeCtx,
) -> Result<Decoded, DecodeError> {
    let shape = Shape {
        working_bytes: pixels.bytes().len() as u64,
        ..Shape::new(pixels.format)
    };
    // For a thumbnail the next step reduces it anyway.
    if ctx.limits.thumbnail || reduction(info, Shape::new(pixels.format), target, ctx)? == 1 {
        return Ok(decoded(pixels, info, false));
    }
    decode_rows(info, shape, target, ctx, |y, out| {
        out.copy_from_slice(pixels.row(y));
        Ok(())
    })
}

pub fn decoded(pixels: PixelBuf, info: &ImageInfo, reduced: bool) -> Decoded {
    Decoded {
        base: Arc::new(pixels),
        gain_map: None,
        second_eye: None,
        orientation: info.orientation,
        full_size: info.full_size(),
        quality: if reduced { Quality::Fit } else { Quality::Full },
    }
}

/// Writes the row with the given number, counted from the top.
pub type ReadRow<'a> = Box<dyn FnMut(u32, &mut [u8]) -> Result<(), DecodeError> + 'a>;

/// A parsed file whose rows can be read one after the other.
pub trait RowFile: Send {
    /// Starts at the first row of the file.
    fn rows(&self) -> Result<ReadRow<'_>, DecodeError>;
}

/// The reader of the simple formats, which are in memory as a whole.
pub struct RowReader<F> {
    pub info: ImageInfo,
    pub shape: Shape,
    pub file: F,
}

impl<F: RowFile> ImageReader for RowReader<F> {
    fn info(&self) -> &ImageInfo {
        &self.info
    }

    fn preview(&mut self, _: u32, _: &DecodeCtx) -> Result<Option<Decoded>, DecodeError> {
        Ok(None)
    }

    fn decode(&mut self, req: &DecodeReq, ctx: &DecodeCtx) -> Result<Decoded, DecodeError> {
        decode_rows(&self.info, self.shape, req.target, ctx, self.file.rows()?)
    }
}

/// The part of a header that most simple formats have. The colours count as assumed sRGB.
pub fn still(format: FormatId, size: Size, alpha: fm_core::Alpha) -> ImageInfo {
    ImageInfo {
        format,
        size,
        orientation: fm_core::Orientation::Normal,
        bits_per_channel: 8,
        alpha,
        color: ColorInfo::Srgb,
        color_assumed: true,
        pages: 1,
        frames: Some(1),
        has_gain_map: false,
    }
}

/// `count` bytes from `start`, or the error for a file that is cut off.
pub fn part(bytes: &Bytes, start: usize, count: usize) -> Result<&[u8], DecodeError> {
    let end = start.checked_add(count).ok_or_else(cut_off)?;
    bytes.get(start..end).ok_or_else(cut_off)
}

pub fn cut_off() -> DecodeError {
    DecodeError::damaged("the file ends too early")
}

/// For damage that a crate describes in words which say nothing to the user. They go to the log.
pub fn spoiled(error: impl std::fmt::Display) -> DecodeError {
    tracing::debug!(%error, "a damaged file");
    DecodeError::damaged("the data of the picture is damaged")
}

#[cfg(test)]
pub mod tests {
    use fm_core::{Alpha, Cancel, Decoder, Limits, MemorySource, Orientation};

    use super::*;

    /// Opens and decodes a file with the default limits.
    pub fn decode(
        decoder: &dyn Decoder,
        file: Vec<u8>,
        target: Target,
    ) -> Result<Decoded, DecodeError> {
        let (cancel, limits) = (Cancel::new(), Limits::for_open());
        let ctx = DecodeCtx::new(&cancel, &limits);
        let mut reader = decoder.open(Arc::new(MemorySource::new(file)), &ctx)?;
        reader.decode(&DecodeReq { page: 0, target }, &ctx)
    }

    fn gradient(info: &ImageInfo, target: Target, limits: &Limits) -> Result<Decoded, DecodeError> {
        let cancel = Cancel::new();
        let ctx = DecodeCtx::new(&cancel, limits);
        let shape = Shape::new(PixelFormat::Gray8);
        decode_rows(info, shape, target, &ctx, |y, out| {
            out.fill((y / 100) as u8);
            Ok(())
        })
    }

    #[test]
    fn long_pictures_are_reduced_to_the_area() {
        let limits = Limits::for_open();
        let fit = Target::Fit {
            width: 1200,
            height: 800,
        };
        let mut info = still(FormatId::Png, Size::new(800, 20_000), Alpha::Opaque);
        let small = gradient(&info, fit, &limits).unwrap();
        assert_eq!(small.base.size(), Size::new(32, 800));
        assert_eq!(small.quality, Quality::Fit);
        assert_eq!(small.full_size, info.size);
        assert_eq!(small.base.row(4), [1; 32]);
        assert_eq!(small.base.row(799), [199; 32]);

        let full = gradient(&info, Target::Full, &limits).unwrap();
        assert_eq!(full.base.size(), info.size);
        assert_eq!(full.quality, Quality::Full);

        // The area is given as displayed.
        info.orientation = Orientation::Rotate90;
        let turned = gradient(&info, fit, &limits).unwrap();
        assert_eq!(turned.base.size(), Size::new(50, 1250));
    }

    #[test]
    fn a_low_limit_reduces_small_pictures_too() {
        let mut limits = Limits::for_open();
        let info = still(FormatId::Png, Size::new(2000, 2000), Alpha::Opaque);
        let fit = Target::Fit {
            width: 300,
            height: 300,
        };
        let whole = gradient(&info, fit, &limits).unwrap();
        assert_eq!(whole.quality, Quality::Full);
        limits.max_output_bytes = 1_000_000;
        let small = gradient(&info, fit, &limits).unwrap();
        assert_eq!(small.base.size(), Size::new(334, 334));
        let refused = gradient(&info, Target::Full, &limits);
        assert!(matches!(refused, Err(DecodeError::TooLarge { .. })));
    }

    #[test]
    fn damage_keeps_the_rows_before_it() {
        let (cancel, limits) = (Cancel::new(), Limits::for_open());
        let ctx = DecodeCtx::new(&cancel, &limits);
        let info = still(FormatId::Bmp, Size::new(2, 4), Alpha::Opaque);
        let shape = Shape {
            bottom_up: true,
            ..Shape::new(PixelFormat::Gray8)
        };
        let stop_at = |stop| {
            decode_rows(&info, shape, Target::Full, &ctx, move |y, out| {
                if y == stop {
                    return Err(cut_off());
                }
                out.fill(9);
                Ok(())
            })
        };
        let Err(DecodeError::Damaged {
            partial: Some(partial),
            ..
        }) = stop_at(1)
        else {
            panic!("no partial picture");
        };
        assert_eq!(partial.base.bytes(), [0, 0, 0, 0, 9, 9, 9, 9]);
        let nothing = stop_at(3);
        assert!(matches!(
            nothing,
            Err(DecodeError::Damaged { partial: None, .. })
        ));
    }
}
