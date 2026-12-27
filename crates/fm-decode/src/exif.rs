use ::exif::{Exif, In, Reader, Tag};
use bytes::Bytes;
use fm_core::Orientation;

/// The parts of an EXIF block that decoding needs.
#[derive(Clone, Default)]
pub struct ExifData {
    pub orientation: Orientation,
    /// The file says that its colours are sRGB.
    pub srgb: bool,
    /// The embedded JPEG, not checked yet.
    pub thumbnail: Option<Bytes>,
}

impl ExifData {
    /// Reads a TIFF structure. A damaged block gives whatever can be read.
    pub fn parse(block: &[u8]) -> Self {
        let exif = Reader::new()
            .continue_on_error(true)
            .read_raw(block.to_vec())
            .or_else(|e| e.distill_partial_result(|_| {}));
        let Ok(exif) = exif else {
            return Self::default();
        };
        Self {
            orientation: uint(&exif, Tag::Orientation, In::PRIMARY)
                .map(Orientation::from_exif)
                .unwrap_or_default(),
            srgb: uint(&exif, Tag::ColorSpace, In::PRIMARY) == Some(1),
            thumbnail: thumbnail(&exif),
        }
    }
}

fn uint(exif: &Exif, tag: Tag, ifd: In) -> Option<u32> {
    exif.get_field(tag, ifd)?.value.get_uint(0)
}

fn thumbnail(exif: &Exif) -> Option<Bytes> {
    let start = uint(exif, Tag::JPEGInterchangeFormat, In::THUMBNAIL)? as usize;
    let len = uint(exif, Tag::JPEGInterchangeFormatLength, In::THUMBNAIL)? as usize;
    let bytes = exif.buf().get(start..)?;
    let bytes = &bytes[..len.min(bytes.len())];
    bytes
        .starts_with(b"\xff\xd8")
        .then(|| Bytes::copy_from_slice(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn damaged_blocks_give_defaults() {
        for block in [&b""[..], b"garbage", b"II\x2a\0\xff\xff\xff\xff"] {
            let exif = ExifData::parse(block);
            assert_eq!(exif.orientation, Orientation::Normal);
            assert!(exif.thumbnail.is_none());
        }
    }

    #[test]
    fn a_cut_block_keeps_what_comes_first() {
        // Two entries are announced, only the orientation is there.
        let block = b"MM\0\x2a\0\0\0\x08\0\x02\x01\x12\0\x03\0\0\0\x01\0\x03\0\0";
        assert_eq!(ExifData::parse(block).orientation, Orientation::Rotate180);
    }
}
