//! Pictures that a crate hands over in a buffer of its own.

use fm_core::{DecodeError, ImageInfo, PixelBuf, PixelFormat, Size};

/// RGBA with 8 bits and the colours of `info`.
pub fn rgba8(info: &ImageInfo, size: Size, data: &[u8]) -> Result<PixelBuf, DecodeError> {
    fill(info, size, PixelFormat::Rgba8, data)
}

/// RGBA with `bits` used of each 16.
pub fn rgba16(
    info: &ImageInfo,
    size: Size,
    data: &mut [u16],
    bits: u8,
) -> Result<PixelBuf, DecodeError> {
    let bits = u32::from(bits).clamp(1, 16);
    if bits < 16 {
        let most = (1_u32 << bits) - 1;
        for value in &mut *data {
            *value = (u32::from(*value).min(most) * 65535 / most) as u16;
        }
    }
    let words = data.iter().copied().map(u16::to_ne_bytes);
    let mut pixels = empty(info, size, PixelFormat::Rgba16, data.len() * 2)?;
    for (out, word) in pixels.bytes_mut().as_chunks_mut().0.iter_mut().zip(words) {
        *out = word;
    }
    Ok(pixels)
}

pub fn fill(
    info: &ImageInfo,
    size: Size,
    format: PixelFormat,
    data: &[u8],
) -> Result<PixelBuf, DecodeError> {
    let mut pixels = empty(info, size, format, data.len())?;
    pixels.bytes_mut().copy_from_slice(data);
    Ok(pixels)
}

fn empty(
    info: &ImageInfo,
    size: Size,
    format: PixelFormat,
    bytes: usize,
) -> Result<PixelBuf, DecodeError> {
    let mut pixels = PixelBuf::new(format, size, info.alpha)?;
    if pixels.bytes().len() != bytes {
        return Err(DecodeError::damaged("the pixels do not fill the picture"));
    }
    pixels.color = info.color.clone();
    pixels.color_assumed = info.color_assumed;
    Ok(pixels)
}
