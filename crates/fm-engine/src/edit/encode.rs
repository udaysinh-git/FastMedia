//! Writes JPEG, PNG, WebP and AVIF. The last two come with batch 20.

use fm_core::{Alpha, ColorInfo, DecodeError, PixelBuf, PixelFormat};
use jpeg_encoder::{ColorType, Encoder, SamplingFactor};

fn wrong(error: impl std::fmt::Display) -> DecodeError {
    DecodeError::damaged(error.to_string())
}

fn check(pixels: &PixelBuf) -> Result<(), DecodeError> {
    if pixels.format == PixelFormat::Rgba8 {
        Ok(())
    } else {
        Err(wrong("only 8 bits can be written"))
    }
}

/// `pixels` are `Rgba8` in sRGB.
pub fn encode_png(pixels: &PixelBuf) -> Result<Vec<u8>, DecodeError> {
    check(pixels)?;
    let is_opaque = pixels.alpha == Alpha::Opaque;
    let mut file = Vec::new();
    let mut encoder = png::Encoder::new(&mut file, pixels.width, pixels.height);
    encoder.set_color(if is_opaque {
        png::ColorType::Rgb
    } else {
        png::ColorType::Rgba
    });
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    let mut writer = encoder.write_header().map_err(wrong)?;
    if is_opaque {
        writer.write_image_data(&opaque(pixels)).map_err(wrong)?;
    } else {
        writer.write_image_data(pixels.bytes()).map_err(wrong)?;
    }
    writer.finish().map_err(wrong)?;
    Ok(file)
}

/// `pixels` are `Rgba8` in sRGB, or in the space of their profile, which goes into the file.
/// Transparent ones lie on white.
pub fn encode_jpeg(pixels: &PixelBuf, quality: u8) -> Result<Vec<u8>, DecodeError> {
    check(pixels)?;
    let side = |side: u32| u16::try_from(side).map_err(|_| wrong("too large for a JPEG file"));
    let (width, height) = (side(pixels.width)?, side(pixels.height)?);
    let mut file = Vec::new();
    let mut encoder = Encoder::new(&mut file, quality);
    if quality >= 90 {
        encoder.set_sampling_factor(SamplingFactor::F_1_1);
    }
    if let ColorInfo::Icc { profile, .. } = &pixels.color {
        encoder.add_icc_profile(profile).map_err(wrong)?;
    }
    encoder
        .encode(&opaque(pixels), width, height, ColorType::Rgb)
        .map_err(wrong)?;
    Ok(file)
}

/// Three bytes for each pixel, over white.
fn opaque(pixels: &PixelBuf) -> Vec<u8> {
    let (all, _) = pixels.bytes().as_chunks::<4>();
    let mut out = Vec::with_capacity(all.len() * 3);
    let is_opaque = pixels.alpha == Alpha::Opaque;
    for &[r, g, b, a] in all {
        let over = |value: u8| {
            if is_opaque || a == 255 {
                return value;
            }
            let sum = u32::from(value) * u32::from(a) + 255 * u32::from(255 - a);
            ((sum + 127) / 255) as u8
        };
        out.extend_from_slice(&[over(r), over(g), over(b)]);
    }
    out
}
