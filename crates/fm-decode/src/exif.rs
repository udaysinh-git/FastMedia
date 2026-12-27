use ::exif::{Exif, In, Reader, Tag, Value};
use bytes::Bytes;
use fm_core::Orientation;

/// The parts of an EXIF block that decoding needs.
#[derive(Clone, Default)]
pub struct ExifData {
    pub orientation: Orientation,
    /// The file says that its colours are sRGB.
    pub srgb: bool,
    /// The file says that its colours are Adobe RGB.
    pub adobe_rgb: bool,
    /// The embedded JPEG, not checked yet.
    pub thumbnail: Option<Bytes>,
}

impl ExifData {
    /// Reads a TIFF structure. A damaged block gives whatever can be read.
    pub fn parse(block: &[u8]) -> Self {
        // Some programs keep the prefix that the block has in JPEG files.
        let block = block.strip_prefix(b"Exif\0\0").unwrap_or(block);
        let exif = Reader::new()
            .continue_on_error(true)
            .read_raw(block.to_vec())
            .or_else(|e| e.distill_partial_result(|_| {}));
        let Ok(exif) = exif else {
            return Self::default();
        };
        let color_space = uint(&exif, Tag::ColorSpace, In::PRIMARY);
        Self {
            orientation: uint(&exif, Tag::Orientation, In::PRIMARY)
                .map(Orientation::from_exif)
                .unwrap_or_default(),
            srgb: color_space == Some(1),
            // The standard has no number for Adobe RGB. Cameras write "uncalibrated" and name it in
            // the interoperability index. Some programs use 2.
            adobe_rgb: color_space == Some(2) || (color_space != Some(1) && has_adobe_index(&exif)),
            thumbnail: thumbnail(&exif),
        }
    }
}

fn has_adobe_index(exif: &Exif) -> bool {
    let index = exif.get_field(Tag::InteroperabilityIndex, In::PRIMARY);
    let Some(Value::Ascii(texts)) = index.map(|field| &field.value) else {
        return false;
    };
    texts.iter().any(|text| text.starts_with(b"R03"))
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
    fn the_interoperability_index_names_adobe_rgb() {
        let entry = |tag: u16, kind: u8, count: u8, value: [u8; 4]| {
            let [high, low] = tag.to_be_bytes();
            let [a, b, c, d] = value;
            [high, low, 0, kind, 0, 0, 0, count, a, b, c, d]
        };
        let file = |space: [u8; 4], index: [u8; 4]| {
            // Three directories: the first at 8, EXIF at 26 and interoperability at 56.
            let mut block = b"MM\0\x2a\0\0\0\x08\0\x01".to_vec();
            block.extend(entry(0x8769, 4, 1, [0, 0, 0, 26]));
            block.extend([0, 0, 0, 0, 0, 2]);
            block.extend(entry(0xa001, 3, 1, space));
            block.extend(entry(0xa005, 4, 1, [0, 0, 0, 56]));
            block.extend([0, 0, 0, 0, 0, 1]);
            block.extend(entry(1, 2, 4, index));
            block.extend([0; 4]);
            ExifData::parse(&block)
        };
        let adobe = file([0xff, 0xff, 0, 0], *b"R03\0");
        assert!(adobe.adobe_rgb && !adobe.srgb);
        let plain = file([0, 1, 0, 0], *b"R98\0");
        assert!(plain.srgb && !plain.adobe_rgb);
    }

    #[test]
    fn a_cut_block_keeps_what_comes_first() {
        // Two entries are announced, only the orientation is there.
        let block = b"MM\0\x2a\0\0\0\x08\0\x02\x01\x12\0\x03\0\0\0\x01\0\x03\0\0";
        assert_eq!(ExifData::parse(block).orientation, Orientation::Rotate180);
    }
}
