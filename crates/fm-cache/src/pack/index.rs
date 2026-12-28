//! The index of one folder: a head, then one record for each time that something was stored.
//!
//! Records are only appended. A later one for the same name takes the place of the earlier one.
//! Each has a checksum, so what a crash has left half written is skipped, and reading goes on at
//! the next possible start.

use std::sync::Arc;
use std::time::Duration;

use fm_core::{PixelFormat, Size, Version};

use super::sum::{sum, sum_of};

const MAGIC: [u8; 4] = *b"FMTP";
/// Of the layout and of the program part that makes thumbnails. Another number means a new start.
const VERSION: u32 = 1;
const HEAD: usize = 20;
const MARK: u8 = 0x52;
const RECORD: usize = 96;
/// Heads and records begin at multiples of this.
pub(super) const ALIGN: usize = 32;

const HAS_ALPHA: u8 = 1;
const HAS_SIZE: u8 = 2;
const HAS_DATE: u8 = 4;
const HAS_LENGTH: u8 = 8;
const HAS_TINY: u8 = 16;
const IS_NOTHING: u8 = 32;

/// What a version looks like in a record.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct Stamp {
    pub size: Option<u64>,
    pub date: Option<i64>,
    pub etag: u64,
}

impl Stamp {
    pub fn of(version: &Version) -> Self {
        Self {
            size: version.size,
            date: version.mtime_ns,
            etag: version.etag.as_ref().map_or(0, |etag| {
                // Two halves, as one checksum has 32 bits.
                let bytes = etag.as_bytes();
                u64::from(sum(bytes)) << 32 | u64::from(sum_of(&[bytes, b"etag"])) | 1
            }),
        }
    }
}

/// Where the blocks of one level are.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Level {
    /// A multiple of 16.
    pub offset: u64,
    pub size: Size,
    pub sum: u32,
}

impl Level {
    pub fn bytes(&self) -> u64 {
        PixelFormat::Bc7.bytes(self.size)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Record {
    pub stamp: Stamp,
    pub has_alpha: bool,
    pub full_size: Size,
    pub duration: Option<Duration>,
    pub average: [u8; 4],
    /// The file was looked at and has no picture.
    pub is_nothing: bool,
    /// Place in the file of tiny pictures, and the checksum.
    pub tiny: Option<(u32, u32)>,
    pub levels: [Option<Level>; 3],
}

impl Record {
    pub fn encode(&self, name: &[u8]) -> Option<Vec<u8>> {
        let name_len = u16::try_from(name.len()).ok()?;
        let flag = |is_set: bool, bit: u8| if is_set { bit } else { 0 };
        let mut out = Vec::with_capacity(RECORD + name.len() + ALIGN);
        out.push(MARK);
        out.push(
            flag(self.has_alpha, HAS_ALPHA)
                | flag(self.stamp.size.is_some(), HAS_SIZE)
                | flag(self.stamp.date.is_some(), HAS_DATE)
                | flag(self.duration.is_some(), HAS_LENGTH)
                | flag(self.tiny.is_some(), HAS_TINY)
                | flag(self.is_nothing, IS_NOTHING),
        );
        out.extend(name_len.to_le_bytes());
        // For the maker of the picture, its origin and the reason of a failure.
        out.extend([0; 4]);
        out.extend(self.stamp.size.unwrap_or(0).to_le_bytes());
        out.extend(self.stamp.date.unwrap_or(0).to_le_bytes());
        out.extend(self.stamp.etag.to_le_bytes());
        out.extend(self.full_size.width.to_le_bytes());
        out.extend(self.full_size.height.to_le_bytes());
        let millis = self.duration.unwrap_or_default().as_millis();
        out.extend(u32::try_from(millis).unwrap_or(u32::MAX).to_le_bytes());
        out.extend(self.average);
        let (slot, tiny_sum) = self.tiny.unwrap_or_default();
        out.extend(slot.to_le_bytes());
        out.extend(tiny_sum.to_le_bytes());
        for level in &self.levels {
            let (offset, size, sum) = level.map_or((0, Size::default(), 0), |level| {
                (level.offset / 16, level.size, level.sum)
            });
            out.extend(u32::try_from(offset).ok()?.to_le_bytes());
            out.extend(u16::try_from(size.width).ok()?.to_le_bytes());
            out.extend(u16::try_from(size.height).ok()?.to_le_bytes());
            out.extend(sum.to_le_bytes());
        }
        let checksum = sum_of(&[&out, name]);
        out.extend(checksum.to_le_bytes());
        out.extend(name);
        out.resize(out.len().next_multiple_of(ALIGN), 0);
        Some(out)
    }

    /// The first record in `bytes`, its name and its length with padding.
    fn decode(bytes: &[u8]) -> Option<(&[u8], Self, usize)> {
        let mut at = Reader(bytes);
        let [mark, flags] = at.take()?;
        if mark != MARK {
            return None;
        }
        let name_len = usize::from(u16::from_le_bytes(at.take()?));
        let name = bytes.get(RECORD..RECORD + name_len)?;
        let _: [u8; 4] = at.take()?;
        let has = |bit: u8| flags & bit != 0;
        let size = u64::from_le_bytes(at.take()?);
        let date = i64::from_le_bytes(at.take()?);
        let etag = u64::from_le_bytes(at.take()?);
        let full_size = Size::new(at.number()?, at.number()?);
        let millis = at.number()?;
        let average = at.take()?;
        let tiny = (at.number()?, at.number()?);
        let mut levels = [None; 3];
        for level in &mut levels {
            let offset = u64::from(at.number()?) * 16;
            let [width, height] = [at.take()?, at.take()?].map(u16::from_le_bytes);
            let size = Size::new(width.into(), height.into());
            let sum = at.number()?;
            *level = (!size.is_empty()).then_some(Level { offset, size, sum });
        }
        if at.number()? != sum_of(&[&bytes[..RECORD - 4], name]) {
            return None;
        }
        let record = Self {
            stamp: Stamp {
                size: has(HAS_SIZE).then_some(size),
                date: has(HAS_DATE).then_some(date),
                etag,
            },
            has_alpha: has(HAS_ALPHA),
            full_size,
            duration: has(HAS_LENGTH).then(|| Duration::from_millis(millis.into())),
            average,
            is_nothing: has(IS_NOTHING),
            tiny: has(HAS_TINY).then_some(tiny),
            levels,
        };
        Some((name, record, (RECORD + name_len).next_multiple_of(ALIGN)))
    }
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (first, rest) = self.0.split_first_chunk::<N>()?;
        self.0 = rest;
        Some(*first)
    }

    fn number(&mut self) -> Option<u32> {
        self.take().map(u32::from_le_bytes)
    }
}

/// The start of an index. `folder` is there for people who look into the file.
pub(super) fn head(generation: u32, folder: &[u8]) -> Vec<u8> {
    let folder = &folder[..folder.len().min(4096)];
    let mut out = MAGIC.to_vec();
    out.extend(VERSION.to_le_bytes());
    out.extend(generation.to_le_bytes());
    out.extend((folder.len() as u32).to_le_bytes());
    out.extend(sum_of(&[&out, folder]).to_le_bytes());
    out.extend(folder);
    out.resize(out.len().next_multiple_of(ALIGN), 0);
    out
}

/// The name of a file and what is known about it.
pub(super) type Named = (Arc<[u8]>, Record);

/// The number of the files that belong to the index, and all good records in their order. `None`
/// for a file of another version or without a good head.
pub(super) fn read(bytes: &[u8]) -> Option<(u32, Vec<Named>)> {
    let mut at = Reader(bytes);
    if at.take()? != MAGIC || at.number()? != VERSION {
        return None;
    }
    let (generation, folder_len, checksum) = (at.number()?, at.number()?, at.number()?);
    let folder_end = HEAD.checked_add(folder_len as usize)?;
    if checksum != sum_of(&[&bytes[..HEAD - 4], bytes.get(HEAD..folder_end)?]) {
        return None;
    }
    let mut records = Vec::new();
    let mut start = folder_end.next_multiple_of(ALIGN);
    while let Some(rest) = bytes.get(start..).filter(|rest| rest.len() >= RECORD) {
        match Record::decode(rest) {
            Some((name, record, used)) => {
                records.push((Arc::from(name), record));
                start += used;
            }
            None => start += ALIGN,
        }
    }
    Some((generation, records))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(n: u32) -> Record {
        Record {
            stamp: Stamp::of(&Version {
                size: Some(n.into()),
                mtime_ns: Some(-5),
                etag: n.is_multiple_of(2).then(|| format!("{n}").into()),
            }),
            has_alpha: n.is_multiple_of(3),
            full_size: Size::new(6000 + n, 4000),
            duration: n.is_multiple_of(5).then(|| Duration::from_millis(n.into())),
            average: [1, 2, 3, 255],
            is_nothing: n.is_multiple_of(7),
            tiny: Some((n, 7)),
            levels: [
                Some(Level {
                    offset: 1600,
                    size: Size::new(160, 107),
                    sum: n,
                }),
                None,
                None,
            ],
        }
    }

    #[test]
    fn a_torn_record_costs_only_itself() {
        let mut bytes = head(3, b"/pictures");
        let mut ends = Vec::new();
        for n in 0..40 {
            let name = format!("{n:0width$}.jpg", width = n as usize);
            bytes.extend(record(n).encode(name.as_bytes()).unwrap());
            ends.push(bytes.len());
        }
        let (generation, all) = read(&bytes).unwrap();
        assert_eq!((generation, all.len()), (3, 40));
        assert!((0..).zip(&all).all(|(n, (_, found))| *found == record(n)));

        // A write can end anywhere, and the space behind may hold zeros.
        for cut in ends[0]..bytes.len() {
            let whole = ends.iter().filter(|end| **end <= cut).count();
            let torn = &bytes[..cut];
            assert!(read(torn).unwrap().1.len() >= whole, "cut at {cut}");
            let mut filled = torn.to_vec();
            filled.resize(cut.next_multiple_of(ALIGN) + 256, 0);
            let later = record(99).encode(b"later").unwrap();
            filled.extend(later);
            let (_, found) = read(&filled).unwrap();
            assert_eq!(&*found.last().unwrap().0, b"later", "cut at {cut}");
            assert!(found.len() > whole);
        }
        // A damaged byte in the middle.
        bytes[ends[5] + 40] ^= 1;
        let (_, found) = read(&bytes).unwrap();
        assert_eq!(found.len(), 39);
    }

    #[test]
    fn another_version_is_no_index() {
        let mut bytes = head(0, b"x");
        assert!(read(&bytes).unwrap().1.is_empty());
        bytes[4] += 1;
        assert!(read(&bytes).is_none());
        assert!(read(b"FMT").is_none());
    }
}
