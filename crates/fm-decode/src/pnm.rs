//! The formats of Netpbm: PBM, PGM and PPM as text or binary, and PAM.

use std::sync::Arc;

use bytes::Bytes;
use fm_core::{
    Alpha, ByteSource, DecodeCtx, DecodeError, Decoder, DecoderCaps, DecoderId, FormatId,
    ImageInfo, ImageReader, PixelFormat, Size,
};

use crate::input;
use crate::linear::zeroed;
use crate::rows::{ReadRow, RowFile, RowReader, Shape, cut_off, part, still};

const FORMAT: FormatId = FormatId::Pnm;

pub struct Pnm;

impl Decoder for Pnm {
    fn id(&self) -> DecoderId {
        DecoderId("pnm.own")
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

struct PnmFile {
    bytes: Bytes,
    pixels: usize,
    width: usize,
    /// 1 for gray, 2 for gray with alpha, 3 for RGB and 4 for RGBA.
    channels: usize,
    max: u32,
    coding: Coding,
}

#[derive(Copy, Clone, PartialEq)]
enum Coding {
    Text,
    /// Single digits, with or without space between them. One is black.
    TextBits,
    /// Rows of bits. One is black.
    Bits,
    /// One byte per sample, or two with the high byte first.
    Binary,
}

fn parse(bytes: Bytes, ctx: &DecodeCtx) -> Result<RowReader<PnmFile>, DecodeError> {
    let kind = *bytes.get(1).ok_or_else(cut_off)?;
    let mut words = Words {
        bytes: &bytes,
        at: 2,
    };
    let (size, channels, max, coding) = if kind == b'7' {
        parse_pam(&mut words)?
    } else {
        let size = Size::new(words.number()?, words.number()?);
        let (channels, coding) = match kind {
            b'1' => (1, Coding::TextBits),
            b'2' => (1, Coding::Text),
            b'3' => (3, Coding::Text),
            b'4' => (1, Coding::Bits),
            b'5' => (1, Coding::Binary),
            b'6' => (3, Coding::Binary),
            _ => return Err(DecodeError::unsupported(FORMAT, "unknown type")),
        };
        let max = match coding {
            Coding::Bits | Coding::TextBits => 1,
            Coding::Text | Coding::Binary => words.number()?,
        };
        (size, channels, max, coding)
    };
    // One white space separates the header from the pixels.
    let pixels = words.at + 1;
    if size.is_empty() || !(1..=65535).contains(&max) {
        return Err(DecodeError::damaged("the header makes no sense"));
    }
    ctx.limits.check_side(size)?;
    if pixels >= bytes.len() {
        return Err(cut_off());
    }
    let alpha = if channels % 2 == 0 {
        Alpha::Straight
    } else {
        Alpha::Opaque
    };
    let format = match (channels, max > 255) {
        (1, false) => PixelFormat::Gray8,
        (1, true) => PixelFormat::Gray16,
        (_, false) => PixelFormat::Rgba8,
        (_, true) => PixelFormat::Rgba16,
    };
    Ok(RowReader {
        info: ImageInfo {
            bits_per_channel: (32 - max.leading_zeros()) as u8,
            ..still(FORMAT, size, alpha)
        },
        shape: Shape::new(format),
        file: PnmFile {
            bytes,
            pixels,
            width: size.width as usize,
            channels,
            max,
            coding,
        },
    })
}

/// Reads the lines of a PAM header. The names of the tuple type add nothing to the depth.
fn parse_pam(words: &mut Words) -> Result<(Size, usize, u32, Coding), DecodeError> {
    let mut size = Size::default();
    let (mut depth, mut max) = (0, 0);
    loop {
        match words.word()? {
            b"WIDTH" => size.width = words.number()?,
            b"HEIGHT" => size.height = words.number()?,
            b"DEPTH" => depth = words.number()?,
            b"MAXVAL" => max = words.number()?,
            b"ENDHDR" => break,
            _ => words.skip_line(),
        }
    }
    if !(1..=4).contains(&depth) {
        let detail = format!("{depth} channels");
        return Err(DecodeError::unsupported(FORMAT, detail));
    }
    Ok((size, depth as usize, max, Coding::Binary))
}

/// Words between white space. Comments run from `#` to the end of the line.
struct Words<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Words<'a> {
    fn skip_line(&mut self) {
        while self.bytes.get(self.at).is_some_and(|byte| *byte != b'\n') {
            self.at += 1;
        }
    }

    fn skip_space(&mut self) -> Result<(), DecodeError> {
        loop {
            match self.bytes.get(self.at) {
                Some(b'#') => self.skip_line(),
                Some(byte) if byte.is_ascii_whitespace() => self.at += 1,
                Some(_) => return Ok(()),
                None => return Err(cut_off()),
            }
        }
    }

    fn word(&mut self) -> Result<&'a [u8], DecodeError> {
        self.skip_space()?;
        let rest = &self.bytes[self.at..];
        let is_end = |byte: &u8| byte.is_ascii_whitespace() || *byte == b'#';
        let len = rest.iter().position(is_end).unwrap_or(rest.len());
        self.at += len;
        Ok(&rest[..len])
    }

    fn number(&mut self) -> Result<u32, DecodeError> {
        self.word()?.iter().try_fold(0_u32, |number, byte| {
            if !byte.is_ascii_digit() {
                return Err(DecodeError::damaged("a number is expected"));
            }
            Ok(number
                .saturating_mul(10)
                .saturating_add(u32::from(byte - b'0')))
        })
    }

    fn bit(&mut self) -> Result<u32, DecodeError> {
        self.skip_space()?;
        let byte = self.bytes[self.at];
        self.at += 1;
        match byte {
            b'0' => Ok(1),
            b'1' => Ok(0),
            _ => Err(DecodeError::damaged("a digit is expected")),
        }
    }
}

impl RowFile for PnmFile {
    fn rows(&self) -> Result<ReadRow<'_>, DecodeError> {
        let mut words = Words {
            bytes: &self.bytes,
            at: self.pixels,
        };
        let count = self.width * self.channels;
        let wide = self.max > 255;
        let row_len = match self.coding {
            Coding::Bits => self.width.div_ceil(8),
            _ => count * if wide { 2 } else { 1 },
        };
        let mut start = self.pixels;
        let mut samples = zeroed::<u32>(count)?;
        Ok(Box::new(move |_, out| {
            match self.coding {
                Coding::Text => {
                    for sample in &mut samples {
                        *sample = words.number()?;
                    }
                }
                Coding::TextBits => {
                    for sample in &mut samples {
                        *sample = words.bit()?;
                    }
                }
                Coding::Bits | Coding::Binary => {
                    let row = part(&self.bytes, start, row_len)?;
                    start += row_len;
                    self.unpack(row, &mut samples);
                }
            }
            if wide {
                let sample = |value: u32| (spread(value, self.max, 65535) as u16).to_ne_bytes();
                fill(
                    &samples,
                    self.channels,
                    out.as_chunks_mut().0,
                    sample,
                    [0xff; 2],
                );
            } else {
                let sample = |value: u32| spread(value, self.max, 255) as u8;
                fill(&samples, self.channels, out, sample, 0xff);
            }
            Ok(())
        }))
    }
}

impl PnmFile {
    fn unpack(&self, row: &[u8], samples: &mut [u32]) {
        if self.coding == Coding::Bits {
            for (x, sample) in samples.iter_mut().enumerate() {
                *sample = u32::from(row[x / 8] & (0x80 >> (x % 8)) == 0);
            }
        } else if self.max > 255 {
            for (sample, stored) in samples.iter_mut().zip(row.as_chunks().0) {
                *sample = u16::from_be_bytes(*stored).into();
            }
        } else {
            for (sample, stored) in samples.iter_mut().zip(row) {
                *sample = u32::from(*stored);
            }
        }
    }
}

/// Values from 0 to `max` spread over 0 to `full`.
fn spread(value: u32, max: u32, full: u32) -> u32 {
    if max == full {
        value.min(max)
    } else {
        (value.min(max) * full + max / 2) / max
    }
}

/// Writes gray pixels as they are and all others as RGBA.
fn fill<S: Copy>(
    samples: &[u32],
    channels: usize,
    out: &mut [S],
    sample: impl Fn(u32) -> S,
    opaque: S,
) {
    if channels == 1 {
        for (out, value) in out.iter_mut().zip(samples) {
            *out = sample(*value);
        }
        return;
    }
    let out = out.as_chunks_mut::<4>().0.iter_mut();
    for (out, pixel) in out.zip(samples.chunks_exact(channels)) {
        *out = match *pixel {
            [gray, alpha] => [sample(gray), sample(gray), sample(gray), sample(alpha)],
            [r, g, b] => [sample(r), sample(g), sample(b), opaque],
            [r, g, b, a] => [sample(r), sample(g), sample(b), sample(a)],
            _ => [opaque; 4],
        };
    }
}

#[cfg(test)]
mod tests {
    use fm_core::Target;

    use super::*;
    use crate::rows::tests::decode;

    fn pixels(file: &[u8]) -> Vec<u8> {
        let decoded = decode(&Pnm, file.to_vec(), Target::Full).unwrap();
        decoded.base.bytes().to_vec()
    }

    #[test]
    fn text_formats() {
        let gray = b"P2 # a comment\n#another one\n3 1\n4\n0 2\n4";
        assert_eq!(pixels(gray), [0, 128, 255]);
        assert_eq!(pixels(b"P3 1 1 255 1 2 300"), [1, 2, 255, 255]);
        assert_eq!(pixels(b"P1\n4 1\n10 0\n1"), [0, 255, 255, 0]);
    }

    #[test]
    fn binary_formats() {
        assert_eq!(
            pixels(b"P4\n9 1\n\x80\x80"),
            [0, 255, 255, 255, 255, 255, 255, 255, 0]
        );
        // The first pixel has the value of a white space.
        assert_eq!(pixels(b"P5\n2 1\n255\n\n\x07"), [10, 7]);
        let wide = pixels(b"P5 1 1 1023 \x03\xff");
        assert_eq!(wide, u16::MAX.to_ne_bytes());
        let deep = pixels(b"P6 1 1 65535\n\x12\x34\0\0\xff\xff");
        let expected = [0x1234_u16, 0, 0xffff, 0xffff].map(u16::to_ne_bytes);
        assert_eq!(deep, expected.as_flattened());
    }

    #[test]
    fn pam_headers() {
        let file = b"P7\nWIDTH 1\nHEIGHT 1\n# note\nDEPTH 2\nMAXVAL 255\nTUPLTYPE GRAYSCALE_ALPHA\nENDHDR\n\x05\x06";
        assert_eq!(pixels(file), [5, 5, 5, 6]);
    }

    #[test]
    fn wrong_numbers_are_damage() {
        for file in [
            &b"P5 0 1 255 \0"[..],
            b"P5 1 1 0 \0",
            b"P5 1 1 65536 \0",
            b"P5 x 1 255 \0",
            b"P5 1",
            b"P5 2 1 255 \0",
            b"P2 2 1 255 1 ",
        ] {
            let result = decode(&Pnm, file.to_vec(), Target::Full);
            assert!(matches!(result, Err(DecodeError::Damaged { .. })));
        }
        let huge = decode(&Pnm, b"P5 99999999999 1 255 \0".to_vec(), Target::Full);
        assert!(matches!(huge, Err(DecodeError::TooLarge { .. })));
    }
}
