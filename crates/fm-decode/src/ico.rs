//! Windows icons and cursors: a list of bitmaps and PNG files.

use std::cmp::Reverse;
use std::sync::Arc;

use bytes::Bytes;
use fm_core::{
    ByteSource, DecodeCtx, DecodeError, DecodeReq, Decoded, Decoder, DecoderCaps, DecoderId,
    FormatId, ImageInfo, ImageReader, MemorySource,
};

use crate::bmp;
use crate::input::{self, u16_le, u32_le};
use crate::png::Png;
use crate::rows::cut_off;

const FORMAT: FormatId = FormatId::Ico;

/// Real icons have about ten pictures.
const MAX_PAGES: usize = 64;

pub struct Ico;

impl Decoder for Ico {
    fn id(&self) -> DecoderId {
        DecoderId("ico.own")
    }

    fn formats(&self) -> &'static [FormatId] {
        &[FORMAT]
    }

    fn caps(&self) -> DecoderCaps {
        DecoderCaps::PAGES
    }

    fn open(
        &self,
        src: Arc<dyn ByteSource>,
        ctx: &DecodeCtx,
    ) -> Result<Box<dyn ImageReader>, DecodeError> {
        let bytes = input::read_whole(&*src, ctx)?;
        let count = usize::from(u16_le(&bytes, 4).ok_or_else(cut_off)?);
        let mut pages = Vec::new();
        let mut error = DecodeError::damaged("the icon holds no pictures");
        for index in 0..count.min(MAX_PAGES) {
            match open_page(&bytes, 6 + index * 16, ctx) {
                Ok(page) => pages.push(page),
                Err(e @ (DecodeError::Cancelled | DecodeError::TimedOut)) => return Err(e),
                Err(e) => error = e,
            }
        }
        // The best picture becomes the first page. The sizes in the list are often wrong.
        pages.sort_by_key(|page| {
            let info = page.reader.info();
            Reverse((info.size.pixels(), page.bits_per_pixel))
        });
        let Some(best) = pages.first() else {
            return Err(error);
        };
        let info = ImageInfo {
            format: FORMAT,
            pages: pages.len() as u32,
            ..best.reader.info().clone()
        };
        Ok(Box::new(IcoReader { info, pages }))
    }
}

struct Page {
    bits_per_pixel: u16,
    reader: Box<dyn ImageReader>,
}

fn open_page(file: &Bytes, entry: usize, ctx: &DecodeCtx) -> Result<Page, DecodeError> {
    let len = u32_le(file, entry + 8).ok_or_else(cut_off)? as usize;
    let start = u32_le(file, entry + 12).ok_or_else(cut_off)? as usize;
    if start >= file.len() {
        return Err(cut_off());
    }
    // The length is wrong in some files, and the decoders find the end on their own.
    let end = start.saturating_add(len).min(file.len()).max(start);
    let picture = file.slice(start..end);
    if picture.starts_with(b"\x89PNG") {
        return Ok(Page {
            bits_per_pixel: 32,
            reader: Png.open(Arc::new(MemorySource::new(picture)), ctx)?,
        });
    }
    Ok(Page {
        bits_per_pixel: u16_le(&picture, 14).unwrap_or(0),
        reader: Box::new(bmp::parse(picture, 0, None, ctx)?),
    })
}

struct IcoReader {
    info: ImageInfo,
    /// From the best to the worst, never empty.
    pages: Vec<Page>,
}

impl ImageReader for IcoReader {
    fn info(&self) -> &ImageInfo {
        &self.info
    }

    fn preview(&mut self, _: u32, _: &DecodeCtx) -> Result<Option<Decoded>, DecodeError> {
        Ok(None)
    }

    fn decode(&mut self, req: &DecodeReq, ctx: &DecodeCtx) -> Result<Decoded, DecodeError> {
        let page = self.pages.get_mut(req.page as usize);
        let page = page.ok_or_else(|| DecodeError::damaged("the icon has no such picture"))?;
        page.reader.decode(&DecodeReq { page: 0, ..*req }, ctx)
    }
}

#[cfg(test)]
mod tests {
    use fm_core::{Alpha, Cancel, Limits, Size};

    use super::*;

    /// A picture with one row. `pixels` are followed by the mask.
    fn bitmap(width: i32, bits: u8, palette: &[u8], pixels: &[u8]) -> Vec<u8> {
        let mut bitmap = 40_u32.to_le_bytes().to_vec();
        bitmap.extend(width.to_le_bytes());
        bitmap.extend(2_i32.to_le_bytes());
        bitmap.extend([1, 0, bits, 0]);
        bitmap.extend([0; 24]);
        bitmap.extend(palette);
        bitmap.extend(pixels);
        bitmap
    }

    fn icon(pictures: &[Vec<u8>]) -> Vec<u8> {
        let mut file = vec![0, 0, 1, 0, pictures.len() as u8, 0];
        let mut start = 6 + pictures.len() * 16;
        for picture in pictures {
            file.extend([1, 1, 0, 0, 1, 0, 0, 0]);
            file.extend((picture.len() as u32).to_le_bytes());
            file.extend((start as u32).to_le_bytes());
            start += picture.len();
        }
        file.extend(pictures.concat());
        file
    }

    fn with_reader<T>(file: Vec<u8>, f: impl FnOnce(&mut dyn ImageReader, &DecodeCtx) -> T) -> T {
        let (cancel, limits) = (Cancel::new(), Limits::for_open());
        let ctx = DecodeCtx::new(&cancel, &limits);
        let mut reader = Ico.open(Arc::new(MemorySource::new(file)), &ctx).unwrap();
        f(&mut *reader, &ctx)
    }

    #[test]
    fn the_mask_makes_pixels_transparent() {
        let palette = [0, 0, 0, 0, 7, 8, 9, 0];
        let picture = bitmap(
            3,
            1,
            &palette,
            &[0b0110_0000, 0, 0, 0, 0b1000_0000, 0, 0, 0],
        );
        with_reader(icon(&[picture]), |reader, ctx| {
            assert_eq!(reader.info().size, Size::new(3, 1));
            assert_eq!(reader.info().alpha, Alpha::Straight);
            let decoded = reader.decode(&DecodeReq::FULL, ctx).unwrap();
            let expected = [0, 0, 0, 0, 9, 8, 7, 255, 9, 8, 7, 255];
            assert_eq!(decoded.base.bytes(), expected);
        });
    }

    #[test]
    fn an_alpha_channel_replaces_the_mask() {
        let pixels = [1, 2, 3, 100, 0x80, 0, 0, 0];
        with_reader(icon(&[bitmap(1, 32, b"", &pixels)]), |reader, ctx| {
            let decoded = reader.decode(&DecodeReq::FULL, ctx).unwrap();
            assert_eq!(decoded.base.bytes(), [3, 2, 1, 100]);
        });
    }

    #[test]
    fn the_largest_picture_comes_first() {
        let small = bitmap(1, 24, b"", &[1, 1, 1, 0, 0, 0, 0, 0]);
        let large = bitmap(2, 24, b"", &[2, 2, 2, 2, 2, 2, 0, 0, 0, 0, 0, 0]);
        let broken = b"nothing".to_vec();
        with_reader(icon(&[small, broken, large]), |reader, ctx| {
            assert_eq!(reader.info().pages, 2);
            assert_eq!(reader.info().format, FormatId::Ico);
            assert_eq!(reader.info().size, Size::new(2, 1));
            let mut page = |page| {
                let req = DecodeReq {
                    page,
                    ..DecodeReq::FULL
                };
                reader.decode(&req, ctx).map(|decoded| decoded.full_size)
            };
            assert_eq!(page(0).unwrap(), Size::new(2, 1));
            assert_eq!(page(1).unwrap(), Size::new(1, 1));
            assert!(page(2).is_err());
        });
    }
}
