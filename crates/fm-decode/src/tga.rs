//! Truevision TGA. The format has no signature, so every field of the header is checked.

use std::sync::Arc;

use bytes::Bytes;
use fm_core::{
    Alpha, ByteSource, DecodeCtx, DecodeError, Decoder, DecoderCaps, DecoderId, FormatId,
    ImageReader, PixelFormat, Size,
};

use crate::input::{self, u16_le, u32_le};
use crate::linear::zeroed;
use crate::rows::{ReadRow, RowFile, RowReader, Shape, cut_off, part, still};

const FORMAT: FormatId = FormatId::Tga;

pub struct Tga;

impl Decoder for Tga {
    fn id(&self) -> DecoderId {
        DecoderId("tga.own")
    }

    fn formats(&self) -> &'static [FormatId] {
        &[FORMAT]
    }

    fn caps(&self) -> DecoderCaps {
        DecoderCaps::empty()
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

struct TgaFile {
    bytes: Bytes,
    width: usize,
    pixels: usize,
    has_runs: bool,
    right_to_left: bool,
    /// Bytes of a stored pixel.
    per_pixel: usize,
    coding: Coding,
}

enum Coding {
    Gray,
    GrayAlpha,
    /// Colours, and the index of the first one.
    Indexed(Vec<[u8; 4]>, usize),
    /// 2, 3 or 4 bytes per pixel. The flag says whether the alpha channel counts.
    Color(bool),
}

fn parse(bytes: Bytes, ctx: &DecodeCtx) -> Result<RowReader<TgaFile>, DecodeError> {
    let head: &[u8; 18] = bytes.first_chunk().ok_or_else(cut_off)?;
    let (id_len, has_palette, kind) = (usize::from(head[0]), head[1], head[2]);
    let word = |at: usize| u16::from_le_bytes([head[at], head[at + 1]]);
    let (first, colors, color_bits) = (word(3), word(5), head[7]);
    let size = Size::new(word(12).into(), word(14).into());
    let (bits, flags) = (head[16], head[17]);
    let unsupported = |detail: &str| DecodeError::unsupported(FORMAT, detail);
    if has_palette > 1 || !matches!(kind, 1..=3 | 9..=11) {
        return Err(unsupported("no picture of a known type"));
    }
    if flags & 0xc0 != 0 {
        return Err(unsupported("interleaved rows"));
    }
    if size.is_empty() {
        return Err(DecodeError::damaged("the picture has no pixels"));
    }
    ctx.limits.check_side(size)?;

    let palette_start = 18 + id_len;
    let color_len = usize::from(color_bits).div_ceil(8);
    let palette_len = if has_palette == 1 {
        usize::from(colors) * color_len
    } else {
        0
    };
    // Four bits of the last byte count the bits of the alpha channel. Writers of the newer version
    // can add that these bits mean nothing.
    let has_alpha = flags & 0x0f != 0 && !alpha_is_void(&bytes);
    let coding = match (kind & 7, bits) {
        (1, 8 | 16) if has_palette == 1 && matches!(color_bits, 15 | 16 | 24 | 32) => {
            let stored = part(&bytes, palette_start, palette_len)?;
            let colors = stored.chunks_exact(color_len);
            Coding::Indexed(
                colors.map(|c| color(c, color_bits == 32)).collect(),
                first.into(),
            )
        }
        (2, 15 | 16 | 24 | 32) => Coding::Color(has_alpha && matches!(bits, 16 | 32)),
        (3, 8) => Coding::Gray,
        (3, 16) => Coding::GrayAlpha,
        _ => return Err(unsupported("no known layout of the pixels")),
    };
    let alpha = match &coding {
        Coding::Gray | Coding::Color(false) => Alpha::Opaque,
        Coding::Indexed(colors, _) if colors.iter().all(|c| c[3] == 255) => Alpha::Opaque,
        _ => Alpha::Straight,
    };
    let format = match coding {
        Coding::Gray => PixelFormat::Gray8,
        _ => PixelFormat::Rgba8,
    };
    let pixels = palette_start + palette_len;
    if pixels >= bytes.len() {
        return Err(cut_off());
    }
    Ok(RowReader {
        info: still(FORMAT, size, alpha),
        shape: Shape {
            bottom_up: flags & 0x20 == 0,
            ..Shape::new(format)
        },
        file: TgaFile {
            bytes,
            width: size.width as usize,
            pixels,
            has_runs: kind & 8 != 0,
            right_to_left: flags & 0x10 != 0,
            per_pixel: usize::from(bits).div_ceil(8),
            coding,
        },
    })
}

/// Reads the attributes type in the extension area of version 2.
fn alpha_is_void(bytes: &[u8]) -> bool {
    let Some(footer) = bytes.len().checked_sub(26) else {
        return false;
    };
    if !bytes[footer + 8..].starts_with(b"TRUEVISION-XFILE") {
        return false;
    }
    let extension = u32_le(bytes, footer).unwrap_or(0) as usize;
    let kind = extension.checked_add(494).and_then(|at| bytes.get(at));
    extension != 0 && kind.is_some_and(|kind| *kind < 3)
}

/// Blue comes first. With two bytes each channel has 5 bits and the highest bit is alpha.
fn color(stored: &[u8], has_alpha: bool) -> [u8; 4] {
    match *stored {
        [low, high] => {
            let pixel = u32::from(u16::from_le_bytes([low, high]));
            let channel = |shift: u32| (((pixel >> shift & 31) * 255 + 15) / 31) as u8;
            let alpha = if has_alpha && high & 0x80 == 0 {
                0
            } else {
                255
            };
            [channel(10), channel(5), channel(0), alpha]
        }
        [blue, green, red] => [red, green, blue, 255],
        [blue, green, red, alpha] => [red, green, blue, if has_alpha { alpha } else { 255 }],
        _ => [0; 4],
    }
}

impl RowFile for TgaFile {
    fn rows(&self) -> Result<ReadRow<'_>, DecodeError> {
        let row_len = self.width * self.per_pixel;
        let mut packets = Packets {
            bytes: &self.bytes,
            at: self.pixels,
            left: 0,
            repeated: None,
        };
        let mut unpacked = zeroed::<u8>(if self.has_runs { row_len } else { 0 })?;
        Ok(Box::new(move |_, out| {
            let row = if self.has_runs {
                packets.read(self.per_pixel, &mut unpacked)?;
                &unpacked[..]
            } else {
                let start = packets.at;
                packets.at += row_len;
                part(&self.bytes, start, row_len)?
            };
            self.convert(row, out);
            Ok(())
        }))
    }
}

impl TgaFile {
    fn convert(&self, row: &[u8], out: &mut [u8]) {
        if let Coding::Gray = self.coding {
            out.copy_from_slice(row);
            if self.right_to_left {
                out.reverse();
            }
            return;
        }
        let out = out.as_chunks_mut::<4>().0;
        for (out, stored) in out.iter_mut().zip(row.chunks_exact(self.per_pixel)) {
            *out = match &self.coding {
                Coding::Indexed(colors, first) => {
                    let index = u16_le(stored, 0).unwrap_or_else(|| stored[0].into());
                    let index = usize::from(index).checked_sub(*first);
                    let color = index.and_then(|index| colors.get(index));
                    color.copied().unwrap_or([0, 0, 0, 255])
                }
                Coding::GrayAlpha => [stored[0], stored[0], stored[0], stored[1]],
                Coding::Color(has_alpha) => color(stored, *has_alpha),
                Coding::Gray => unreachable!("copied above"),
            };
        }
        if self.right_to_left {
            out.reverse();
        }
    }
}

/// The run length coding. A packet may go on in the next row.
struct Packets<'a> {
    bytes: &'a Bytes,
    at: usize,
    /// Pixels that are left of the current packet.
    left: usize,
    /// Position of the pixel that the current packet repeats.
    repeated: Option<usize>,
}

impl Packets<'_> {
    fn read(&mut self, per_pixel: usize, row: &mut [u8]) -> Result<(), DecodeError> {
        let mut rest = row;
        while !rest.is_empty() {
            if self.left == 0 {
                let head = part(self.bytes, self.at, 1)?[0];
                self.at += 1;
                self.left = usize::from(head & 0x7f) + 1;
                self.repeated = (head & 0x80 != 0).then_some(self.at);
                if self.repeated.is_some() {
                    self.at += per_pixel;
                }
            }
            let count = self.left.min(rest.len() / per_pixel);
            let (now, later) = rest.split_at_mut(count * per_pixel);
            if let Some(pixel) = self.repeated {
                let pixel = part(self.bytes, pixel, per_pixel)?;
                for out in now.chunks_exact_mut(per_pixel) {
                    out.copy_from_slice(pixel);
                }
            } else {
                now.copy_from_slice(part(self.bytes, self.at, now.len())?);
                self.at += now.len();
            }
            self.left -= count;
            rest = later;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use fm_core::Target;

    use super::*;
    use crate::rows::tests::decode;

    fn file(kind: u8, size: [u8; 2], bits: u8, flags: u8, data: &[u8]) -> Vec<u8> {
        let mut file = vec![0, 0, kind, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        file.extend([size[0], 0, size[1], 0, bits, flags]);
        file.extend(data);
        file
    }

    fn pixels(file: Vec<u8>) -> Vec<u8> {
        let decoded = decode(&Tga, file, Target::Full).unwrap();
        decoded.base.bytes().to_vec()
    }

    #[test]
    fn the_first_row_can_be_any_corner() {
        for (flags, expected) in [
            (0x00, [3, 4, 1, 2]),
            (0x10, [4, 3, 2, 1]),
            (0x20, [1, 2, 3, 4]),
            (0x30, [2, 1, 4, 3]),
        ] {
            assert_eq!(pixels(file(3, [2, 2], 8, flags, &[1, 2, 3, 4])), expected);
        }
    }

    #[test]
    fn packets_cross_rows() {
        // Three times 7, then three literal pixels.
        let runs = [0x82, 7, 0x02, 1, 2, 3];
        assert_eq!(pixels(file(11, [2, 3], 8, 0x20, &runs)), [7, 7, 7, 1, 2, 3]);
        let cut = decode(&Tga, file(11, [2, 3], 8, 0x20, &runs[..4]), Target::Full);
        let Err(DecodeError::Damaged {
            partial: Some(partial),
            ..
        }) = cut
        else {
            panic!("no partial picture: {cut:?}");
        };
        assert_eq!(partial.base.bytes()[..2], [7, 7]);
    }

    #[test]
    fn colours_and_alpha() {
        let data = [1, 2, 3, 4];
        assert_eq!(pixels(file(2, [1, 1], 32, 8, &data)), [3, 2, 1, 4]);
        assert_eq!(pixels(file(2, [1, 1], 32, 0, &data)), [3, 2, 1, 255]);
        assert_eq!(pixels(file(2, [1, 1], 24, 0, &data)), [3, 2, 1, 255]);
        let red = [0x00, 0x7c];
        assert_eq!(pixels(file(2, [1, 1], 16, 0, &red)), [255, 0, 0, 255]);
        assert_eq!(pixels(file(2, [1, 1], 16, 1, &red)), [255, 0, 0, 0]);
        assert_eq!(pixels(file(3, [1, 1], 16, 8, &[5, 6])), [5, 5, 5, 6]);
    }

    #[test]
    fn a_palette_may_start_at_any_index() {
        let mut file = file(1, [3, 1], 8, 0, &[1, 2, 3, 4, 5, 6, 10, 11, 12]);
        file[1] = 1;
        file[3] = 10;
        file[5] = 2;
        file[7] = 24;
        let expected = [3, 2, 1, 255, 6, 5, 4, 255, 0, 0, 0, 255];
        assert_eq!(pixels(file), expected);
    }

    #[test]
    fn text_is_not_a_picture() {
        let text = b"This is only a text with the wrong extension.".to_vec();
        let result = decode(&Tga, text, Target::Full);
        assert!(matches!(result, Err(DecodeError::Unsupported { .. })));
    }
}
