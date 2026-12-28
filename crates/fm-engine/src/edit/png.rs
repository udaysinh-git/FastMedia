//! Turns and cuts a PNG file with the depth, the palette, the colour profile and the texts that it
//! has.

use std::io::{Cursor, Error, ErrorKind, Result};

use fm_core::{Orientation, Size};

use super::crop::Crop;
use super::tags::Tags;

const START: &[u8] = b"\x89PNG\r\n\x1A\n";
/// For one picture, more than the program opens.
const MOST_BYTES: usize = 4 << 30;

fn wrong(error: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> Error {
    Error::new(ErrorKind::InvalidData, error)
}

type Chunk<'a> = (&'a [u8], &'a [u8]);

/// Name and contents of each chunk.
fn chunks(file: &[u8]) -> Result<Vec<Chunk<'_>>> {
    let mut rest = file
        .strip_prefix(START)
        .ok_or_else(|| wrong("not a PNG file"))?;
    let mut all = Vec::new();
    while let Some((length, after)) = rest.split_first_chunk::<4>() {
        let length = u32::from_be_bytes(*length) as usize;
        let name = after.get(..4);
        let data = after
            .get(4..)
            .and_then(|data| data.split_at_checked(length));
        let (Some(name), Some((data, after))) = (name, data) else {
            return Err(wrong("the file ends too early"));
        };
        all.push((name, data));
        rest = after.get(4..).unwrap_or_default();
        if name == b"IEND" {
            return Ok(all);
        }
    }
    Err(wrong("the file ends too early"))
}

fn put(out: &mut Vec<u8>, name: &[u8], data: &[u8]) {
    let mut sum = u32::MAX;
    for byte in name.iter().chain(data) {
        sum ^= u32::from(*byte);
        for _ in 0..8 {
            sum = sum >> 1 ^ if sum & 1 == 1 { 0xEDB8_8320 } else { 0 };
        }
    }
    out.extend((data.len() as u32).to_be_bytes());
    out.extend(name);
    out.extend(data);
    out.extend((!sum).to_be_bytes());
}

/// The file with the picture turned by `orient` and then cut. The error is `Unsupported` when it
/// moves. The crop must not be turned by an angle.
pub(super) fn edited(file: &[u8], orient: Orientation, crop: Option<&Crop>) -> Result<Vec<u8>> {
    let old = chunks(file)?;
    if old.iter().any(|(name, _)| *name == b"acTL") {
        return Err(ErrorKind::Unsupported.into());
    }
    let limits = png::Limits { bytes: MOST_BYTES };
    let mut decoder = png::Decoder::new_with_limits(Cursor::new(file), limits);
    decoder.set_transformations(png::Transformations::IDENTITY);
    let mut reader = decoder.read_info().map_err(wrong)?;
    let length = reader.output_buffer_size();
    let mut pixels = vec![0; length.ok_or(ErrorKind::OutOfMemory)?];
    let info = reader.next_frame(&mut pixels).map_err(wrong)?;
    let palette = reader.info().palette.clone();
    let stored = Size::new(info.width, info.height);
    let picture = orient.apply(stored);
    let ([left, top], size) = match crop {
        Some(crop) => crop.pixels(picture),
        None => ([0, 0], picture),
    };

    let bits = info.color_type.samples() * info.bit_depth as usize;
    let line = (size.width as usize * bits).div_ceil(8);
    let mut out = vec![0; line * size.height as usize];
    let (right, bottom) = (stored.width - 1, stored.height - 1);
    for y in 0..size.height {
        for x in 0..size.width {
            let (u, v) = (x + left, y + top);
            let (from_x, from_y) = match orient {
                Orientation::Normal => (u, v),
                Orientation::FlipH => (right - u, v),
                Orientation::Rotate180 => (right - u, bottom - v),
                Orientation::FlipV => (u, bottom - v),
                Orientation::Transpose => (v, u),
                Orientation::Rotate90 => (v, bottom - u),
                Orientation::Transverse => (right - v, bottom - u),
                Orientation::Rotate270 => (right - v, u),
            };
            let from = from_y as usize * info.line_size;
            let to = y as usize * line;
            let (from_x, x) = (from_x as usize * bits, x as usize * bits);
            if bits >= 8 {
                let bytes = bits / 8;
                let from = from + from_x / 8;
                out[to + x / 8..][..bytes].copy_from_slice(&pixels[from..from + bytes]);
            } else {
                // The first pixel is in the upper bits.
                let value = pixels[from + from_x / 8] << (from_x % 8) >> (8 - bits);
                out[to + x / 8] |= value << (8 - bits) >> (x % 8);
            }
        }
    }

    let mut packed = Vec::new();
    let mut encoder = png::Encoder::new(&mut packed, size.width, size.height);
    encoder.set_color(info.color_type);
    encoder.set_depth(info.bit_depth);
    if let Some(palette) = palette {
        encoder.set_palette(palette);
    }
    let mut writer = encoder.write_header().map_err(wrong)?;
    writer.write_image_data(&out).map_err(wrong)?;
    writer.finish().map_err(wrong)?;

    let new = chunks(&packed)?;
    let mut out = START.to_vec();
    let mut has_pixels = false;
    for (name, data) in old {
        match name {
            b"IHDR" | b"IDAT" if has_pixels => {}
            b"IHDR" | b"IDAT" => {
                has_pixels = name == b"IDAT";
                let same = new.iter().filter(|(new, _)| *new == name);
                same.for_each(|(name, data)| put(&mut out, name, data));
            }
            b"pHYs" if data.len() == 9 && orient.swaps_axes() => {
                let data = [&data[4..8], &data[..4], &data[8..]].concat();
                put(&mut out, name, &data);
            }
            b"eXIf" => {
                if let Some(mut tags) = Tags::new(data.to_owned()) {
                    tags.set_pixels(size, false);
                    put(&mut out, name, &tags.into_bytes());
                }
            }
            _ => put(&mut out, name, data),
        }
    }
    Ok(out)
}

/// The texts and the EXIF block of `old` for `new`, a PNG file with other pixels.
pub(super) fn with_texts(new: &[u8], old: &[u8], size: Size) -> Result<Vec<u8>> {
    let mut out = START.to_vec();
    for (index, (name, data)) in chunks(new)?.into_iter().enumerate() {
        put(&mut out, name, data);
        // Right after the header they are allowed.
        if index > 0 {
            continue;
        }
        for (name, data) in chunks(old)? {
            match name {
                b"tEXt" | b"zTXt" | b"iTXt" => put(&mut out, name, data),
                b"eXIf" => {
                    if let Some(mut tags) = Tags::new(data.to_owned()) {
                        tags.set_pixels(size, true);
                        put(&mut out, name, &tags.into_bytes());
                    }
                }
                _ => {}
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use fm_testkit::corpus_bytes;

    use super::*;

    #[test]
    fn four_turns_of_a_png_give_the_same_pixels() {
        let file = corpus_bytes("c.png");
        let read = |file: &[u8]| {
            let mut reader = png::Decoder::new(Cursor::new(file)).read_info().unwrap();
            let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
            let info = reader.next_frame(&mut pixels).unwrap();
            (info, pixels)
        };
        let mut turned = file.clone();
        for step in 0..4 {
            turned = edited(&turned, Orientation::Rotate90, None).unwrap();
            assert_eq!(read(&turned).1 == read(&file).1, step == 3);
        }
        assert!(read(&turned) == read(&file));
        assert!(edited(&corpus_bytes("animated.png"), Orientation::Rotate90, None).is_err());
    }
}
