//! Radiance HDR pictures.

use std::sync::Arc;

use bytes::Bytes;
use fm_core::{
    Alpha, ByteSource, ColorInfo, DecodeCtx, DecodeError, Decoder, DecoderCaps, DecoderId,
    FormatId, ImageInfo, ImageReader, Orientation, PixelFormat, Size,
};

use crate::input;
use crate::linear::{to_half, zeroed};
use crate::rows::{ReadRow, RowFile, RowReader, Shape, cut_off, part, still};

const FORMAT: FormatId = FormatId::Hdr;

pub struct Hdr;

impl Decoder for Hdr {
    fn id(&self) -> DecoderId {
        DecoderId("hdr.own")
    }

    fn formats(&self) -> &'static [FormatId] {
        &[FORMAT]
    }

    fn caps(&self) -> DecoderCaps {
        DecoderCaps::HDR
    }

    fn open(
        &self,
        src: Arc<dyn ByteSource>,
        ctx: &DecodeCtx,
    ) -> Result<Box<dyn ImageReader>, DecodeError> {
        let bytes = input::read_whole(&*src, ctx)?;
        Ok(Box::new(parse(bytes, ctx)?))
    }
}

struct HdrFile {
    bytes: Bytes,
    pixels: usize,
    width: usize,
    /// The values are CIE XYZ, else red, green and blue.
    is_xyz: bool,
}

fn parse(bytes: Bytes, ctx: &DecodeCtx) -> Result<RowReader<HdrFile>, DecodeError> {
    let mut at = 0;
    let mut line = || {
        let rest = bytes.get(at..)?;
        let len = rest.iter().position(|byte| *byte == b'\n')?;
        at += len + 1;
        Some(rest[..len].trim_ascii())
    };
    let mut is_xyz = false;
    // The header ends with an empty line.
    loop {
        match line().ok_or_else(cut_off)? {
            b"" => break,
            b"FORMAT=32-bit_rle_xyze" => is_xyz = true,
            _ => {}
        }
    }
    let shape = line().ok_or_else(cut_off)?;
    let (size, orientation) =
        parse_shape(shape).ok_or_else(|| DecodeError::damaged("the size cannot be read"))?;
    if size.is_empty() {
        return Err(DecodeError::damaged("the picture has no pixels"));
    }
    ctx.limits.check_side(size)?;
    Ok(RowReader {
        info: ImageInfo {
            orientation,
            bits_per_channel: 16,
            // BT.709 primaries with linear values.
            color: ColorInfo::Cicp {
                primaries: 1,
                transfer: 8,
                matrix: 0,
                full_range: true,
            },
            ..still(FORMAT, size, Alpha::Opaque)
        },
        shape: Shape::new(PixelFormat::Rgba16F),
        file: HdrFile {
            pixels: at,
            width: size.width as usize,
            is_xyz,
            bytes,
        },
    })
}

/// Reads a line such as `-Y 480 +X 640`. The first axis counts the rows of the file. A minus in
/// front of Y means from top to bottom.
fn parse_shape(line: &[u8]) -> Option<(Size, Orientation)> {
    let line = std::str::from_utf8(line).ok()?;
    let mut words = line.split_ascii_whitespace();
    let mut axis = || Some((words.next()?, words.next()?.parse::<u32>().ok()?));
    let ((rows, height), (columns, width)) = (axis()?, axis()?);
    let orientation = match (rows, columns) {
        ("-Y", "+X") => Orientation::Normal,
        ("-Y", "-X") => Orientation::FlipH,
        ("+Y", "-X") => Orientation::Rotate180,
        ("+Y", "+X") => Orientation::FlipV,
        ("+X", "-Y") => Orientation::Transpose,
        ("-X", "-Y") => Orientation::Rotate90,
        ("-X", "+Y") => Orientation::Transverse,
        ("+X", "+Y") => Orientation::Rotate270,
        _ => return None,
    };
    Some((Size::new(width, height), orientation))
}

/// XYZ to BT.709. Equal values are white in these files.
const FROM_XYZ: [[f32; 3]; 3] = [
    [2.5653, -1.1668, -0.3984],
    [-1.0221, 1.9783, 0.0438],
    [0.0747, -0.2519, 1.1772],
];

/// Red, green and blue with a common exponent.
type Rgbe = [u8; 4];

impl RowFile for HdrFile {
    fn rows(&self) -> Result<ReadRow<'_>, DecodeError> {
        let mut at = self.pixels;
        let mut row = zeroed::<Rgbe>(self.width)?;
        // The exponent counts from 128 and the values are fractions of 256.
        let mut scales = [0.0; 256];
        for (exponent, scale) in (0..).zip(&mut scales).skip(1) {
            *scale = 2_f32.powi(exponent - 136);
        }
        Ok(Box::new(move |_, out| {
            at = read_scanline(&self.bytes, at, &mut row)?;
            let out = out.as_chunks_mut::<2>().0.as_chunks_mut::<4>().0;
            for (out, [r, g, b, exponent]) in out.iter_mut().zip(&row) {
                let scale = scales[usize::from(*exponent)];
                let mut color = [*r, *g, *b].map(|value| f32::from(value) * scale);
                if self.is_xyz {
                    let [x, y, z] = color;
                    color = FROM_XYZ.map(|row| row[0] * x + row[1] * y + row[2] * z);
                }
                let [r, g, b] = color.map(|value| to_half(value).to_ne_bytes());
                *out = [r, g, b, to_half(1.0).to_ne_bytes()];
            }
            Ok(())
        }))
    }
}

/// Fills `row` from the data at `at` and returns where the next row starts.
fn read_scanline(bytes: &Bytes, at: usize, row: &mut [Rgbe]) -> Result<usize, DecodeError> {
    let head = part(bytes, at, 4)?;
    let len = usize::from(u16::from_be_bytes([head[2], head[3]]));
    if head[..2] != [2, 2] || head[2] >= 0x80 || !(8..0x8000).contains(&row.len()) {
        return read_plain(bytes, at, row);
    }
    if len != row.len() {
        return Err(DecodeError::damaged("a row has the wrong length"));
    }
    let mut at = at + 4;
    for channel in 0..4 {
        let mut x = 0;
        while x < row.len() {
            let count = usize::from(part(bytes, at, 1)?[0]);
            // Above 128 one value is repeated.
            let (count, stored) = if count > 128 {
                (count - 128, 1)
            } else {
                (count, count)
            };
            let values = part(bytes, at + 1, stored)?;
            let pixels = row.get_mut(x..x + count).filter(|_| count > 0);
            let pixels = pixels.ok_or_else(|| DecodeError::damaged("a run is too long"))?;
            for (i, pixel) in pixels.iter_mut().enumerate() {
                pixel[channel] = values[i % stored];
            }
            x += count;
            at += 1 + stored;
        }
    }
    Ok(at)
}

/// Whole pixels one after the other. In old files 1, 1, 1 repeats the last one.
fn read_plain(bytes: &Bytes, mut at: usize, row: &mut [Rgbe]) -> Result<usize, DecodeError> {
    let (mut x, mut shift) = (0, 0);
    while x < row.len() {
        let pixel = *part(bytes, at, 4)?.first_chunk().ok_or_else(cut_off)?;
        at += 4;
        if let [1, 1, 1, count] = pixel
            && x > 0
        {
            let count = usize::from(count).checked_shl(shift).unwrap_or(usize::MAX);
            let end = x.saturating_add(count).min(row.len());
            let last = row[x - 1];
            row[x..end].fill(last);
            x = end;
            // Repeat marks in a row are the digits of one long count.
            shift += 8;
        } else {
            row[x] = pixel;
            x += 1;
            shift = 0;
        }
    }
    Ok(at)
}

#[cfg(test)]
mod tests {
    use fm_core::{Decoded, Target};

    use super::*;
    use crate::linear::from_half;
    use crate::rows::tests::decode;

    fn file(shape: &str, pixels: &[u8]) -> Vec<u8> {
        let head = format!("#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n{shape}\n");
        [head.as_bytes(), pixels].concat()
    }

    fn reds(decoded: &Decoded) -> Vec<f32> {
        let samples = decoded.base.bytes().as_chunks().0;
        let samples = samples.iter().map(|s| from_half(u16::from_ne_bytes(*s)));
        samples.step_by(4).collect()
    }

    #[test]
    fn values_share_an_exponent() {
        let pixels = [128, 64, 0, 129, 128, 0, 0, 132, 200, 200, 200, 0];
        let decoded = decode(&Hdr, file("-Y 1 +X 3", &pixels), Target::Full).unwrap();
        assert_eq!(decoded.base.format, PixelFormat::Rgba16F);
        assert_eq!(reds(&decoded), [1.0, 8.0, 0.0]);
        let first: Vec<f32> = decoded.base.bytes()[..8]
            .as_chunks()
            .0
            .iter()
            .map(|s| from_half(u16::from_ne_bytes(*s)))
            .collect();
        assert_eq!(first, [1.0, 0.5, 0.0, 1.0]);
    }

    #[test]
    fn xyz_becomes_red_green_and_blue() {
        let head = b"#?RADIANCE\nFORMAT=32-bit_rle_xyze\n\n-Y 1 +X 2\n";
        // White, then the red of BT.709.
        let pixels = [128, 128, 128, 129, 129, 65, 5, 128];
        let file = [&head[..], &pixels].concat();
        let decoded = decode(&Hdr, file, Target::Full).unwrap();
        let samples = decoded.base.bytes().as_chunks::<2>().0;
        let samples: Vec<f32> = { samples.iter() }
            .map(|s| from_half(u16::from_ne_bytes(*s)))
            .collect();
        for white in &samples[..3] {
            assert!((white - 1.0).abs() < 0.001, "{samples:?}");
        }
        assert!(samples[4] > 0.9, "{samples:?}");
        assert!(
            samples[5].abs() < 0.03 && samples[6].abs() < 0.03,
            "{samples:?}"
        );
    }

    #[test]
    fn both_kinds_of_runs() {
        #[rustfmt::skip]
        let new = [
            2, 2, 0, 8,
            130, 128, 6, 0, 128, 0, 128, 0, 128,
            136, 0,
            136, 0,
            136, 129,
        ];
        let decoded = decode(&Hdr, file("-Y 1 +X 8", &new), Target::Full).unwrap();
        assert_eq!(reds(&decoded), [1.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0]);

        let old = [128, 0, 0, 129, 1, 1, 1, 2, 0, 0, 0, 0];
        let decoded = decode(&Hdr, file("-Y 1 +X 4", &old), Target::Full).unwrap();
        assert_eq!(reds(&decoded), [1.0, 1.0, 1.0, 0.0]);
    }

    #[test]
    fn the_axes_give_the_orientation() {
        let pixels = [0; 24];
        let turned = decode(&Hdr, file("+X 3 +Y 2", &pixels), Target::Full).unwrap();
        assert_eq!(turned.base.size(), Size::new(2, 3));
        assert_eq!(turned.full_size, Size::new(3, 2));
        // The first row of the file is the left column, from bottom to top.
        assert_eq!(turned.orientation.to_stored([0.0, 1.0]), [0.0, 0.0]);
        assert_eq!(turned.orientation.to_stored([0.0, 0.0]), [1.0, 0.0]);
    }

    #[test]
    fn wrong_runs_are_damage() {
        for pixels in [
            &[2, 2, 0, 8, 137, 1][..],
            &[2, 2, 0, 8, 0, 0],
            &[2, 2, 0, 9, 136, 1],
            &[2, 2, 0, 8],
        ] {
            let result = decode(&Hdr, file("-Y 1 +X 8", pixels), Target::Full);
            assert!(matches!(result, Err(DecodeError::Damaged { .. })));
        }
    }
}
