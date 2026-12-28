//! What the folders of servers held the last time, so that a folder is on screen before its server
//! has answered, and also when it does not answer.

use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use fm_core::{EntryFlags, Location, MediaKind, PlaceId, SourceKey, VPath, Version, tune};

use super::Originals;
use crate::storage::{Entry, Name, Stat};

/// About a million files with short names.
const ROOM: u64 = 64 << 20;
const FORMAT: &[u8; 4] = b"FML1";

/// One small file for each folder, in a folder for each place. The oldest ones make room.
pub struct Listings(Originals);

impl Listings {
    /// Touches the disk only with the first folder.
    pub fn new(folder: impl Into<PathBuf>) -> Self {
        Self(Originals::new(folder, ROOM))
    }

    /// Bytes that are kept of one place. Reads the disk.
    pub fn size_of(&self, place: PlaceId) -> u64 {
        self.0.size_of(place)
    }

    /// Removes what is kept of one place.
    pub fn forget(&self, place: PlaceId) -> std::io::Result<()> {
        self.0.forget(place)
    }

    pub(super) fn get(&self, place: PlaceId, folder: &VPath) -> Option<(Vec<Entry>, SystemTime)> {
        if !tune::KEEP_LISTINGS.is_on() {
            return None;
        }
        let bytes = self.0.get(place, &key(place, folder), None)?;
        let kept = read(&bytes, folder);
        if kept.is_none() {
            tracing::debug!("a kept folder cannot be read");
        }
        kept
    }

    pub(super) fn put(&self, place: PlaceId, folder: &VPath, entries: &[Entry], now: SystemTime) {
        if tune::KEEP_LISTINGS.is_on() {
            let bytes = write(folder, entries, now);
            self.0.put(place, &key(place, folder), &bytes);
        }
    }
}

fn key(place: PlaceId, folder: &VPath) -> SourceKey {
    let location = Location {
        place,
        path: folder.clone(),
        member: None,
    };
    SourceKey::new(&place.0.to_le_bytes(), &location, &Version::default())
}

pub(super) fn write(folder: &VPath, entries: &[Entry], now: SystemTime) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(entries.len() * 48 + 64);
    bytes.extend(FORMAT);
    let since = now.duration_since(SystemTime::UNIX_EPOCH);
    bytes.extend(since.unwrap_or_default().as_secs().to_le_bytes());
    let text = |bytes: &mut Vec<u8>, text: &[u8]| {
        bytes.extend((text.len() as u32).to_le_bytes());
        bytes.extend(text);
    };
    text(&mut bytes, folder.as_bytes());
    for entry in entries {
        let (is_text, name) = match &entry.name {
            Name::Text(name) => (true, name.as_bytes()),
            Name::Bytes(name) => (false, &name[..]),
            // Only of this computer.
            Name::Native(_) => continue,
        };
        let stat = &entry.stat;
        let marks = [
            stat.kind == MediaKind::Folder,
            is_text,
            stat.size.is_some(),
            stat.mtime_ns.is_some(),
        ];
        let marks = marks
            .iter()
            .rev()
            .fold(0, |all, mark| all << 1 | u8::from(*mark));
        bytes.push(marks);
        bytes.push(stat.flags.bits());
        bytes.extend(stat.size.unwrap_or_default().to_le_bytes());
        bytes.extend(stat.mtime_ns.unwrap_or_default().to_le_bytes());
        text(&mut bytes, name);
    }
    bytes
}

/// `None` for a file that is damaged or belongs to another folder.
pub(super) fn read(bytes: &[u8], folder: &VPath) -> Option<(Vec<Entry>, SystemTime)> {
    let mut rest = bytes.strip_prefix(FORMAT)?;
    let since = u64::from_le_bytes(take(&mut rest)?);
    let time = SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(since))?;
    if text(&mut rest)? != folder.as_bytes() {
        return None;
    }
    let mut entries = Vec::new();
    while !rest.is_empty() {
        let [marks] = take(&mut rest)?;
        let [flags] = take(&mut rest)?;
        let size = u64::from_le_bytes(take(&mut rest)?);
        let mtime_ns = i64::from_le_bytes(take(&mut rest)?);
        let name = text(&mut rest)?;
        let is = |bit: u8| marks & 1 << bit != 0;
        let name = match std::str::from_utf8(name) {
            Ok(name) if is(1) => Name::Text(name.to_owned()),
            _ => Name::Bytes(name.to_owned()),
        };
        let kind = if is(0) {
            MediaKind::Folder
        } else {
            MediaKind::from_name(&name.display())
        };
        let stat = Stat {
            kind,
            size: is(2).then_some(size),
            mtime_ns: is(3).then_some(mtime_ns),
            flags: EntryFlags::from_bits_truncate(flags),
        };
        entries.push(Entry { name, stat });
    }
    Some((entries, time))
}

fn take<const N: usize>(rest: &mut &[u8]) -> Option<[u8; N]> {
    let (first, after) = rest.split_first_chunk::<N>()?;
    *rest = after;
    Some(*first)
}

fn text<'a>(rest: &mut &'a [u8]) -> Option<&'a [u8]> {
    let len = u32::from_le_bytes(take(rest)?);
    let (text, after) = rest.split_at_checked(len as usize)?;
    *rest = after;
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_is_read_as_it_was_written() {
        let entry = |name: Name, kind, size| Entry {
            name,
            stat: Stat {
                kind,
                size,
                mtime_ns: Some(-5),
                flags: EntryFlags::HIDDEN,
            },
        };
        let entries = vec![
            entry(Name::Text("a b".into()), MediaKind::Folder, None),
            entry(Name::Bytes(b"\xff.jpg".to_vec()), MediaKind::Image, Some(7)),
        ];
        let time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000);
        let folder = VPath::remote("/photos");
        let bytes = write(&folder, &entries, time);
        assert_eq!(read(&bytes, &folder), Some((entries, time)));
        assert_eq!(read(&bytes, &VPath::remote("/other")), None);
        for end in 0..bytes.len() {
            // A file that was cut off is no reason to stop.
            let _ = read(&bytes[..end], &folder);
        }
    }
}
