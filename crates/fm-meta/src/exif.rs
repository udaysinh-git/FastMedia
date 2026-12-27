//! A reader for the TIFF structure that EXIF is stored in.
//!
//! A directory is a list of entries of 12 bytes: tag, type, count, and the value or where it lies.
//! Every place comes from the file, so each read is checked, and a damaged entry is left out.

/// The longest text that is kept, in bytes.
const MOST_TEXT: usize = 4096;
/// A directory with more entries than any camera writes is damaged.
const MOST_ENTRIES: usize = 1000;

/// What a photograph says about how it was taken. Texts are as the file has them, trimmed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Exif {
    /// From 1 to 8, as the standard counts.
    pub orientation: Option<u32>,
    pub make: Option<String>,
    pub model: Option<String>,
    pub lens: Option<String>,
    /// In millimetres.
    pub focal_length: Option<f64>,
    /// What gives the same view on 35 mm film.
    pub focal_length_35: Option<u32>,
    /// The f-number.
    pub aperture: Option<f64>,
    /// In seconds.
    pub exposure: Option<f64>,
    pub iso: Option<u32>,
    /// In EV.
    pub bias: Option<f64>,
    /// Year, month, day, hour, minute and second on the clock of the camera.
    pub taken: Option<[u32; 6]>,
    /// Latitude and longitude in degrees, positive to the north and to the east.
    pub position: Option<[f64; 2]>,
    /// In metres above the sea.
    pub altitude: Option<f64>,
    pub description: Option<String>,
    pub artist: Option<String>,
    pub copyright: Option<String>,
    pub software: Option<String>,
}

struct Tiff<'a> {
    bytes: &'a [u8],
    big: bool,
}

#[derive(Clone, Copy)]
struct Entry<'a> {
    kind: u16,
    data: &'a [u8],
}

impl Exif {
    /// Reads a TIFF structure, with or without the prefix that it has in JPEG files. `None` when it
    /// is none.
    pub fn parse(block: &[u8]) -> Option<Self> {
        let block = block.strip_prefix(b"Exif\0\0").unwrap_or(block);
        let big = match block.get(..4)? {
            [b'I', b'I', 42, 0] => false,
            [b'M', b'M', 0, 42] => true,
            _ => return None,
        };
        let tiff = Tiff { bytes: block, big };
        let mut exif = Self::default();
        let first = tiff.u32(4)? as usize;
        let (mut camera, mut place, mut changed) = (None, None, None);
        tiff.each(first, |tag, entry| match tag {
            0x010E => exif.description = tiff.text(entry),
            0x010F => exif.make = tiff.text(entry),
            0x0110 => exif.model = tiff.text(entry),
            0x0112 => exif.orientation = tiff.uint(entry),
            0x0131 => exif.software = tiff.text(entry),
            0x0132 => changed = tiff.time(entry),
            0x013B => exif.artist = tiff.text(entry),
            0x8298 => exif.copyright = tiff.text(entry),
            0x8769 => camera = tiff.uint(entry),
            0x8825 => place = tiff.uint(entry),
            _ => {}
        });
        if let Some(at) = camera {
            tiff.each(at as usize, |tag, entry| match tag {
                0x829A => exif.exposure = tiff.number(entry, 0),
                0x829D => exif.aperture = tiff.number(entry, 0),
                0x8827 => exif.iso = tiff.uint(entry),
                0x9003 => exif.taken = tiff.time(entry),
                0x9204 => exif.bias = tiff.number(entry, 0),
                0x920A => exif.focal_length = tiff.number(entry, 0),
                0xA405 => exif.focal_length_35 = tiff.uint(entry),
                0xA434 => exif.lens = tiff.text(entry),
                _ => {}
            });
        }
        // Zero stands for "unknown" in all of these.
        exif.exposure = exif.exposure.filter(|value| *value > 0.0);
        exif.aperture = exif.aperture.filter(|value| *value > 0.0);
        exif.focal_length = exif.focal_length.filter(|value| *value > 0.0);
        exif.focal_length_35 = exif.focal_length_35.filter(|value| *value > 0);
        exif.iso = exif.iso.filter(|value| *value > 0);
        exif.taken = exif.taken.or(changed);
        if let Some(at) = place {
            tiff.place(at as usize, &mut exif);
        }
        Some(exif)
    }

    /// Nothing that a person wants to read.
    pub fn is_empty(&self) -> bool {
        let nothing = Self {
            orientation: self.orientation,
            ..Self::default()
        };
        *self == nothing
    }
}

impl<'a> Tiff<'a> {
    fn short(&self, bytes: &[u8]) -> Option<u16> {
        let bytes = bytes.get(..2)?.try_into().ok()?;
        Some(if self.big {
            u16::from_be_bytes(bytes)
        } else {
            u16::from_le_bytes(bytes)
        })
    }

    fn long(&self, bytes: &[u8]) -> Option<u32> {
        let bytes = bytes.get(..4)?.try_into().ok()?;
        Some(if self.big {
            u32::from_be_bytes(bytes)
        } else {
            u32::from_le_bytes(bytes)
        })
    }

    fn u32(&self, at: usize) -> Option<u32> {
        self.long(self.bytes.get(at..)?)
    }

    /// Calls `found` with every entry of a directory that can be read.
    fn each(&self, at: usize, mut found: impl FnMut(u16, Entry<'a>)) {
        let Some(count) = self.bytes.get(at..).and_then(|rest| self.short(rest)) else {
            return;
        };
        for index in 0..usize::from(count).min(MOST_ENTRIES) {
            let start = at + 2 + index * 12;
            let Some(entry) = self.bytes.get(start..start + 12) else {
                return;
            };
            if let Some((tag, entry)) = self.entry(entry) {
                found(tag, entry);
            }
        }
    }

    fn entry(&self, entry: &'a [u8]) -> Option<(u16, Entry<'a>)> {
        let tag = self.short(entry)?;
        let kind = self.short(&entry[2..])?;
        let count = self.long(&entry[4..])? as usize;
        let size = match kind {
            1 | 2 | 6 | 7 => 1,
            3 | 8 => 2,
            4 | 9 | 11 => 4,
            5 | 10 | 12 => 8,
            _ => return None,
        };
        let len = count.checked_mul(size)?;
        let data = if len <= 4 {
            &entry[8..8 + len]
        } else {
            let at = self.long(&entry[8..])? as usize;
            self.bytes.get(at..at.checked_add(len)?)?
        };
        Some((tag, Entry { kind, data }))
    }

    fn uint(&self, entry: Entry<'_>) -> Option<u32> {
        match entry.kind {
            1 => entry.data.first().copied().map(u32::from),
            3 => self.short(entry.data).map(u32::from),
            4 => self.long(entry.data),
            _ => None,
        }
    }

    /// The value at `index`. Fractions without a denominator are none.
    fn number(&self, entry: Entry<'_>, index: usize) -> Option<f64> {
        if !matches!(entry.kind, 5 | 10) {
            return self.uint(entry).filter(|_| index == 0).map(f64::from);
        }
        let above = self.long(entry.data.get(index * 8..)?)?;
        let below = self.long(entry.data.get(index * 8 + 4..)?)?;
        let part = |value: u32| match entry.kind {
            10 => f64::from(value.cast_signed()),
            _ => f64::from(value),
        };
        (below != 0).then(|| part(above) / part(below))
    }

    fn text(&self, entry: Entry<'_>) -> Option<String> {
        if entry.kind != 2 {
            return None;
        }
        let data = &entry.data[..entry.data.len().min(MOST_TEXT)];
        let end = data.iter().position(|byte| *byte == 0);
        let text = String::from_utf8_lossy(&data[..end.unwrap_or(data.len())]);
        // Line breaks and other controls would tear the rows of the panel apart.
        let text = text.replace(|c: char| c.is_control(), " ");
        let text = text.trim();
        (!text.is_empty()).then(|| text.to_owned())
    }

    /// `2025:03:14 18:22:05`
    fn time(&self, entry: Entry<'_>) -> Option<[u32; 6]> {
        let text = self.text(entry)?;
        let mut parts = text.split([':', ' ', '-', '/', 'T']);
        let mut time = [0; 6];
        for part in &mut time {
            *part = parts.next()?.parse().ok()?;
        }
        let is_date = time[0] > 0 && (1..=12).contains(&time[1]) && (1..=31).contains(&time[2]);
        is_date.then_some(time)
    }

    fn place(&self, at: usize, exif: &mut Exif) {
        let mut sides = [None; 2];
        let mut signs = [1.0; 2];
        let mut below_sea = false;
        self.each(at, |tag, entry| match tag {
            1 | 3 if matches!(entry.data.first(), Some(b'S' | b'W' | b's' | b'w')) => {
                signs[usize::from(tag / 2)] = -1.0;
            }
            2 | 4 => {
                // Degrees, minutes and seconds. The later two may be missing.
                let part = |index| self.number(entry, index).unwrap_or(0.0);
                let degrees = self.number(entry, 0);
                let whole = degrees.map(|value| value + part(1) / 60.0 + part(2) / 3600.0);
                sides[usize::from(tag / 2 - 1)] = whole;
            }
            5 => below_sea = entry.data.first() == Some(&1),
            6 => exif.altitude = self.number(entry, 0),
            _ => {}
        });
        if below_sea {
            exif.altitude = exif.altitude.map(|value| -value);
        }
        if let [Some(north), Some(east)] = sides
            && north <= 90.0
            && east <= 180.0
        {
            exif.position = Some([north * signs[0], east * signs[1]]);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs::File;
    use std::path::Path;

    use crate::read_exif;

    #[test]
    fn a_photograph_says_how_it_was_taken() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR"));
        let read = |file: &str| read_exif(&mut File::open(folder.join(file)).unwrap()).unwrap();
        // One entry in the byte order of Intel, and a small picture behind it.
        let turned = read("../../corpus/b.jpg").unwrap();
        assert_eq!(turned.orientation, Some(6));
        assert!(turned.is_empty());
        // All that the info panel shows, in the byte order of Motorola.
        let photo = read("tests/photo.jpg").unwrap();
        assert_eq!(photo.make.as_deref(), Some("Pencil"));
        assert_eq!(photo.model.as_deref(), Some("Pencil P1"));
        assert_eq!(photo.lens.as_deref(), Some("P 35mm F1.8"));
        assert_eq!((photo.aperture, photo.exposure), (Some(2.8), Some(0.004)));
        assert_eq!((photo.iso, photo.focal_length), (Some(400), Some(35.0)));
        assert_eq!(photo.taken, Some([2025, 3, 14, 18, 22, 5]));
        let [north, east] = photo.position.unwrap();
        assert!((north - 38.7197).abs() < 0.0001 && (east + 9.1325).abs() < 0.0001);
        assert_eq!(photo.altitude, Some(110.0));
        assert_eq!(read("../../corpus/c.png"), None);
    }
}
