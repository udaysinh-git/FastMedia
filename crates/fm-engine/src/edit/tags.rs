//! Changes single values of an EXIF block and leaves everything else where it is.

use fm_core::{Orientation, Size};

const ORIENTATION: u16 = 0x0112;
const EXIF: u16 = 0x8769;
const COLOR_SPACE: u16 = 0xA001;
const WIDTH: u16 = 0xA002;
const HEIGHT: u16 = 0xA003;
const THUMB: u16 = 0x0201;
const THUMB_LENGTH: u16 = 0x0202;

/// A TIFF structure. The values that others point to never move, so notes of the camera with fixed
/// places in the file stay right.
pub(super) struct Tags {
    data: Vec<u8>,
    is_big: bool,
}

impl Tags {
    /// `None` when it is damaged.
    pub fn new(data: Vec<u8>) -> Option<Self> {
        let is_big = match data.get(..4)? {
            b"MM\0\x2A" => true,
            b"II\x2A\0" => false,
            _ => return None,
        };
        let tags = Self { data, is_big };
        tags.entries(tags.first()?)?;
        Some(tags)
    }

    pub fn empty() -> Self {
        Self {
            data: b"II\x2A\0\x08\0\0\0\0\0\0\0\0\0".to_vec(),
            is_big: false,
        }
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.data
    }

    fn u16(&self, at: usize) -> Option<u16> {
        let bytes = self.data.get(at..at + 2)?.try_into().ok()?;
        Some(if self.is_big {
            u16::from_be_bytes(bytes)
        } else {
            u16::from_le_bytes(bytes)
        })
    }

    fn u32(&self, at: usize) -> Option<u32> {
        let bytes = self.data.get(at..at + 4)?.try_into().ok()?;
        Some(if self.is_big {
            u32::from_be_bytes(bytes)
        } else {
            u32::from_le_bytes(bytes)
        })
    }

    fn put_u32(&mut self, at: usize, value: u32) {
        let bytes = if self.is_big {
            value.to_be_bytes()
        } else {
            value.to_le_bytes()
        };
        if let Some(place) = self.data.get_mut(at..at + 4) {
            place.copy_from_slice(&bytes);
        }
    }

    /// A number as it stands in an entry: the kind, the count and the value.
    fn number(&self, value: u32) -> [u8; 10] {
        let mut out = [0; 10];
        let (kind, count) = if self.is_big {
            (4_u16.to_be_bytes(), 1_u32.to_be_bytes())
        } else {
            (4_u16.to_le_bytes(), 1_u32.to_le_bytes())
        };
        let mut value_bytes = if self.is_big {
            value.to_be_bytes()
        } else {
            value.to_le_bytes()
        };
        out[..2].copy_from_slice(&kind);
        // Readers expect the short kind for small numbers.
        if let Ok(short) = u16::try_from(value) {
            out[usize::from(self.is_big)] = 3;
            let short = if self.is_big {
                short.to_be_bytes()
            } else {
                short.to_le_bytes()
            };
            value_bytes = [short[0], short[1], 0, 0];
        }
        out[2..6].copy_from_slice(&count);
        out[6..].copy_from_slice(&value_bytes);
        out
    }

    /// Where the first directory is.
    fn first(&self) -> Option<usize> {
        usize::try_from(self.u32(4)?).ok()
    }

    /// Where the entries of the directory at `at` begin.
    fn entries(&self, at: usize) -> Option<Vec<usize>> {
        let count = usize::from(self.u16(at)?);
        // The place of the next directory follows.
        self.data.get(at..at + 6 + 12 * count)?;
        Some((0..count).map(|index| at + 2 + 12 * index).collect())
    }

    fn find(&self, directory: usize, tag: u16) -> Option<usize> {
        let entries = self.entries(directory)?;
        entries.into_iter().find(|at| self.u16(*at) == Some(tag))
    }

    fn value(&self, directory: usize, tag: u16) -> Option<u32> {
        let entry = self.find(directory, tag)?;
        match self.u16(entry + 2)? {
            3 => self.u16(entry + 8).map(u32::from),
            _ => self.u32(entry + 8),
        }
    }

    /// Changes a value of the directory that the number at `pointer` leads to. A directory without
    /// room for a new one moves to the end.
    fn set(&mut self, pointer: usize, tag: u16, value: u32) -> Option<()> {
        let directory = usize::try_from(self.u32(pointer)?).ok()?;
        let number = self.number(value);
        if let Some(entry) = self.find(directory, tag) {
            self.data[entry + 2..entry + 12].copy_from_slice(&number);
            return Some(());
        }
        let entries = self.entries(directory)?;
        let end = directory + 2 + 12 * entries.len();
        let before = entries
            .iter()
            .filter(|at| self.u16(**at) < Some(tag))
            .count();
        let split = directory + 2 + 12 * before;
        let short = |value: u16| {
            if self.is_big {
                value.to_be_bytes()
            } else {
                value.to_le_bytes()
            }
        };
        let mut new = short(u16::try_from(entries.len() + 1).ok()?).to_vec();
        new.extend(&self.data[directory + 2..split]);
        new.extend(short(tag));
        new.extend(number);
        new.extend(&self.data[split..end + 4]);
        if !self.data.len().is_multiple_of(2) {
            self.data.push(0);
        }
        let place = u32::try_from(self.data.len()).ok()?;
        self.data.extend(new);
        self.put_u32(pointer, place);
        Some(())
    }

    pub fn set_orientation(&mut self, orient: Orientation) {
        self.set(4, ORIENTATION, orient.exif().into());
    }

    /// The pixels are others than before: upright, of this size, and in sRGB when `srgb` is set.
    /// The small picture inside is out of date, and may show what was cut away.
    pub fn set_pixels(&mut self, size: Size, srgb: bool) {
        self.set_orientation(Orientation::Normal);
        self.drop_thumbnail();
        let Some(first) = self.first() else { return };
        if let Some(pointer) = self.find(first, EXIF).map(|entry| entry + 8) {
            self.set(pointer, WIDTH, size.width);
            self.set(pointer, HEIGHT, size.height);
            if srgb {
                self.set(pointer, COLOR_SPACE, 1);
            }
        }
    }

    fn drop_thumbnail(&mut self) -> Option<()> {
        let first = self.first()?;
        let link = first + 2 + 12 * self.entries(first)?.len();
        let second = usize::try_from(self.u32(link)?).ok()?;
        self.put_u32(link, 0);
        let start = usize::try_from(self.value(second, THUMB)?).ok()?;
        let length = usize::try_from(self.value(second, THUMB_LENGTH)?).ok()?;
        self.data
            .get_mut(start..start.checked_add(length)?)?
            .fill(0);
        Some(())
    }
}

/// The same value in an XMP packet, which some programs trust more. Its length stays.
pub(super) fn set_xmp_orientation(packet: &mut [u8], orient: Orientation) {
    const NAME: &[u8] = b"tiff:Orientation";
    let mut from = 0;
    while let Some(found) = packet[from..]
        .windows(NAME.len())
        .position(|part| part == NAME)
    {
        from += found + NAME.len();
        // `="6"` or `>6<`.
        let rest = &packet[from..];
        let skip = rest
            .iter()
            .take_while(|byte| b" =\"'>".contains(byte))
            .count();
        if let [b'1'..=b'8', b'"' | b'\'' | b'<', ..] = rest[skip..] {
            packet[from + skip] = b'0' + orient.exif();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_is_changed_or_added() {
        let mut tags = Tags::empty();
        tags.set_orientation(Orientation::Rotate90);
        tags.set_orientation(Orientation::Rotate180);
        let first = tags.first().unwrap();
        assert_eq!(tags.entries(first).unwrap().len(), 1);
        assert_eq!(tags.value(first, ORIENTATION), Some(3));

        let mut big = Tags::new(b"MM\0\x2A\0\0\0\x08\0\0\0\0\0\0".to_vec()).unwrap();
        big.set(4, 0x0132, 70_000).unwrap();
        big.set_orientation(Orientation::Rotate270);
        let first = big.first().unwrap();
        assert_eq!(big.value(first, ORIENTATION), Some(8));
        assert_eq!(big.value(first, 0x0132), Some(70_000));
        assert_eq!(big.u16(first + 2), Some(ORIENTATION), "in rising order");
    }

    #[test]
    fn both_forms_in_xmp_are_changed() {
        let mut packet = *b"<a tiff:Orientation=\"6\"/><tiff:Orientation>8</tiff:Orientation>";
        set_xmp_orientation(&mut packet, Orientation::Normal);
        let wanted = b"<a tiff:Orientation=\"1\"/><tiff:Orientation>1</tiff:Orientation>";
        assert_eq!(&packet, wanted);
    }
}
