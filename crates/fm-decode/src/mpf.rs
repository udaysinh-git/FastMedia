//! The index of a file with several JPEG pictures (CIPA DC-007). Cameras use it for previews that
//! are larger than the EXIF thumbnail.

use bytes::Bytes;

/// The large thumbnails that the index names. `block` is the index, which is a TIFF structure, and
/// `at` its position in the file. Damaged entries are left out.
pub fn previews(file: &Bytes, block: &[u8], at: u64) -> Vec<Bytes> {
    let index = Index {
        block,
        big_endian: block.starts_with(b"MM"),
    };
    index.previews(file, at).unwrap_or_default()
}

struct Index<'a> {
    block: &'a [u8],
    big_endian: bool,
}

impl Index<'_> {
    fn previews(&self, file: &Bytes, at: u64) -> Option<Vec<Bytes>> {
        const ENTRY_LIST: u16 = 0xb002;
        const ENTRY_LEN: usize = 16;
        /// VGA is 1, Full HD is 2.
        const LARGE_THUMBNAIL: u32 = 0x01_0000;

        let directory = self.u32(4)? as usize;
        let count = usize::from(self.u16(directory)?);
        let field = (0..count)
            .filter_map(|i| directory.checked_add(2 + i * 12))
            .find(|field| self.u16(*field) == Some(ENTRY_LIST))?;
        let (len, start) = (self.u32(field + 4)? as usize, self.u32(field + 8)? as usize);
        let entries = self.block.get(start..start.checked_add(len)?)?;
        let entries = (0..entries.len() / ENTRY_LEN).map(|i| start + i * ENTRY_LEN);
        let preview = |entry: usize| {
            let kind = self.u32(entry)? & 0xff_ffff;
            let size = self.u32(entry + 4)? as usize;
            let start = at.checked_add(self.u32(entry + 8)?.into())?;
            let start = usize::try_from(start).ok()?;
            let end = start.checked_add(size)?;
            let bytes = file.get(start..end)?;
            let is_preview = kind & 0xff_0000 == LARGE_THUMBNAIL;
            (is_preview && bytes.starts_with(b"\xff\xd8")).then(|| file.slice(start..end))
        };
        Some(entries.filter_map(preview).collect())
    }

    fn u16(&self, at: usize) -> Option<u16> {
        let bytes = *self.block.get(at..)?.first_chunk()?;
        Some(if self.big_endian {
            u16::from_be_bytes(bytes)
        } else {
            u16::from_le_bytes(bytes)
        })
    }

    fn u32(&self, at: usize) -> Option<u32> {
        let bytes = *self.block.get(at..)?.first_chunk()?;
        Some(if self.big_endian {
            u32::from_be_bytes(bytes)
        } else {
            u32::from_le_bytes(bytes)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index(kind: u32, size: u32, offset: u32) -> Vec<u8> {
        let mut block =
            b"II\x2a\0\x08\0\0\0\x01\0\x02\xb0\x07\0\x10\0\0\0\x1a\0\0\0\0\0\0\0".to_vec();
        for value in [kind, size, offset, 0] {
            block.extend(value.to_le_bytes());
        }
        block
    }

    #[test]
    fn only_large_thumbnails_inside_the_file_count() {
        let file = Bytes::from_static(b"head\xff\xd8small\xff\xd9");
        let find = |kind, size, offset| previews(&file, &index(kind, size, offset), 1);
        let found = find(0x01_0002, 9, 3);
        assert_eq!(found, [&b"\xff\xd8small\xff\xd9"[..]]);
        // The main picture, a gain map, an entry past the end and one that is no JPEG.
        assert!(find(0x2003_0000, 9, 3).is_empty());
        assert!(find(0, 9, 3).is_empty());
        assert!(find(0x01_0002, 10, 3).is_empty());
        assert!(find(0x01_0002, 9, u32::MAX).is_empty());
        assert!(find(0x01_0002, 8, 4).is_empty());
    }

    #[test]
    fn damaged_blocks_give_nothing() {
        let file = Bytes::from_static(b"\xff\xd8");
        let whole = index(0x01_0001, 2, 0);
        for len in 0..whole.len() {
            assert!(previews(&file, &whole[..len], 0).is_empty());
        }
    }
}
