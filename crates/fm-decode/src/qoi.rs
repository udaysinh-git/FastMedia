//! The Quite OK Image format, see qoiformat.org.

use std::sync::Arc;

use bytes::Bytes;
use fm_core::{
    Alpha, ByteSource, ColorInfo, DecodeCtx, DecodeError, Decoder, DecoderCaps, DecoderId,
    FormatId, ImageInfo, ImageReader, PixelFormat, Size,
};

use crate::input;
use crate::rows::{ReadRow, RowFile, RowReader, Shape, cut_off, still};

const FORMAT: FormatId = FormatId::Qoi;

pub struct Qoi;

impl Decoder for Qoi {
    fn id(&self) -> DecoderId {
        DecoderId("qoi.own")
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
        let head: &[u8; 14] = bytes.first_chunk().ok_or_else(cut_off)?;
        let [_, _, _, _, w0, w1, w2, w3, h0, h1, h2, h3, channels, curve] = *head;
        let size = Size::new(
            u32::from_be_bytes([w0, w1, w2, w3]),
            u32::from_be_bytes([h0, h1, h2, h3]),
        );
        if size.is_empty() {
            return Err(DecodeError::damaged("the picture has no pixels"));
        }
        ctx.limits.check_side(size)?;
        let alpha = if channels == 3 {
            Alpha::Opaque
        } else {
            Alpha::Straight
        };
        let color = if curve == 1 {
            // BT.709 primaries with linear values.
            ColorInfo::Cicp {
                primaries: 1,
                transfer: 8,
                matrix: 0,
                full_range: true,
            }
        } else {
            ColorInfo::Srgb
        };
        Ok(Box::new(RowReader {
            info: ImageInfo {
                color,
                color_assumed: false,
                ..still(FORMAT, size, alpha)
            },
            shape: Shape::new(PixelFormat::Rgba8),
            file: QoiFile(bytes),
        }))
    }
}

struct QoiFile(Bytes);

impl RowFile for QoiFile {
    fn rows(&self) -> Result<ReadRow<'_>, DecodeError> {
        let mut state = State {
            rest: &self.0[14..],
            pixel: [0, 0, 0, 255],
            seen: [[0; 4]; 64],
            run: 0,
        };
        Ok(Box::new(move |_, out| {
            for out in out.as_chunks_mut().0 {
                *out = state.next().ok_or_else(cut_off)?;
            }
            Ok(())
        }))
    }
}

struct State<'a> {
    rest: &'a [u8],
    pixel: [u8; 4],
    /// Earlier pixels by their hash.
    seen: [[u8; 4]; 64],
    /// How often the last pixel comes again.
    run: u8,
}

impl State<'_> {
    fn next(&mut self) -> Option<[u8; 4]> {
        if self.run > 0 {
            self.run -= 1;
            return Some(self.pixel);
        }
        let [r, g, b, a] = self.pixel;
        let (&tag, rest) = self.rest.split_first()?;
        self.rest = rest;
        self.pixel = match tag {
            0xfe => {
                let [r, g, b] = self.take()?;
                [r, g, b, a]
            }
            0xff => self.take()?,
            0x00..0x40 => self.seen[usize::from(tag)],
            0x40..0x80 => {
                let change = |shift: u8| (tag >> shift & 3).wrapping_sub(2);
                [
                    r.wrapping_add(change(4)),
                    g.wrapping_add(change(2)),
                    b.wrapping_add(change(0)),
                    a,
                ]
            }
            0x80..0xc0 => {
                let [other] = self.take()?;
                let green = (tag & 63).wrapping_sub(32);
                let change = |nibble: u8| green.wrapping_add(nibble).wrapping_sub(8);
                [
                    r.wrapping_add(change(other >> 4)),
                    g.wrapping_add(green),
                    b.wrapping_add(change(other & 15)),
                    a,
                ]
            }
            0xc0..=0xfd => {
                self.run = tag & 63;
                self.pixel
            }
        };
        let hash = [3_u8, 5, 7, 11]
            .iter()
            .zip(self.pixel)
            .fold(0_u8, |hash, (factor, value)| {
                hash.wrapping_add(value.wrapping_mul(*factor))
            });
        self.seen[usize::from(hash % 64)] = self.pixel;
        Some(self.pixel)
    }

    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (bytes, rest) = self.rest.split_first_chunk()?;
        self.rest = rest;
        Some(*bytes)
    }
}

#[cfg(test)]
mod tests {
    use fm_core::Target;

    use super::*;
    use crate::rows::tests::decode;

    fn file(width: u8, chunks: &[u8]) -> Vec<u8> {
        let mut file = b"qoif".to_vec();
        file.extend([0, 0, 0, width, 0, 0, 0, 1, 4, 0]);
        file.extend(chunks);
        file.extend([0, 0, 0, 0, 0, 0, 0, 1]);
        file
    }

    #[test]
    fn every_kind_of_chunk() {
        #[rustfmt::skip]
        let chunks = [
            0xfe, 10, 20, 30,       // new colour, alpha stays
            0x40 | 0b0011_1001,      // +1, 0, -1
            0x80 | 35, 0x4a,        // green +3, red -4 and blue +2 more than that
            0xc1,                   // twice the same
            0xff, 1, 2, 3, 4,       // new colour with alpha
            // The place of 10, 20, 30, 255: (30 + 100 + 210 + 2805) % 64.
            9,
        ];
        let decoded = decode(&Qoi, file(7, &chunks), Target::Full).unwrap();
        #[rustfmt::skip]
        assert_eq!(decoded.base.bytes(), [
            10, 20, 30, 255,
            11, 20, 29, 255,
            10, 23, 34, 255,
            10, 23, 34, 255,
            10, 23, 34, 255,
            1, 2, 3, 4,
            10, 20, 30, 255,
        ]);
    }

    #[test]
    fn a_cut_file_is_damaged() {
        let mut cut = file(200, &[0xc1]);
        cut.truncate(15);
        let result = decode(&Qoi, cut, Target::Full);
        assert!(matches!(result, Err(DecodeError::Damaged { .. })));
    }
}
