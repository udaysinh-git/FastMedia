use std::borrow::Cow;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A list of items shown together, for example an open folder.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub struct SetId(pub u32);

/// Stable for the life of an open set. Slots are never reused, a rename keeps the slot.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub struct ItemId {
    pub set: SetId,
    pub slot: u32,
}

#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub struct PlaceId(pub u32);

impl PlaceId {
    pub const LOCAL: Self = Self(0);
}

/// A path in its native form. Names need not be valid Unicode.
#[derive(Clone, Eq, PartialEq, Hash)]
pub struct VPath(Repr);

// Rebuilding a local path from bytes needs unsafe code on Windows, so both forms are kept.
#[derive(Clone, Eq, PartialEq, Hash)]
enum Repr {
    Local(Arc<Path>),
    Remote(Arc<[u8]>),
}

impl VPath {
    pub fn local(path: impl Into<PathBuf>) -> Self {
        Self(Repr::Local(path.into().into()))
    }

    /// Bytes as the server sent them, separated by `/`.
    pub fn remote(path: impl Into<Vec<u8>>) -> Self {
        Self(Repr::Remote(path.into().into()))
    }

    pub fn as_local(&self) -> Option<&Path> {
        match &self.0 {
            Repr::Local(path) => Some(path),
            Repr::Remote(_) => None,
        }
    }

    pub fn as_bytes(&self) -> &[u8] {
        match &self.0 {
            Repr::Local(path) => path.as_os_str().as_encoded_bytes(),
            Repr::Remote(path) => path,
        }
    }

    /// For display only: bytes that are not Unicode are replaced.
    pub fn to_string_lossy(&self) -> Cow<'_, str> {
        match &self.0 {
            Repr::Local(path) => path.to_string_lossy(),
            Repr::Remote(path) => String::from_utf8_lossy(path),
        }
    }
}

impl fmt::Debug for VPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.to_string_lossy(), f)
    }
}

/// A path inside an archive.
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct MemberPath(pub Arc<[u8]>);

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct Location {
    pub place: PlaceId,
    pub path: VPath,
    pub member: Option<MemberPath>,
}

/// Identifies one version of a file. Used in every cache key.
#[derive(Clone, Debug, Default, Eq, PartialEq, Hash)]
pub struct Version {
    pub size: Option<u64>,
    pub mtime_ns: Option<i64>,
    pub etag: Option<Arc<str>>,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub struct SourceKey(pub [u8; 16]);

impl SourceKey {
    /// `volume` separates local volumes and remote places, so that a second disk mounted at
    /// the same path gives other keys.
    pub fn new(volume: &[u8], location: &Location, version: &Version) -> Self {
        let mut hasher = blake3::Hasher::new();
        let mut part = |bytes: Option<&[u8]>| {
            // The length in front keeps ("ab", "c") and ("a", "bc") apart.
            let len = bytes.map_or(u64::MAX, |b| b.len() as u64);
            hasher.update(&len.to_le_bytes());
            hasher.update(bytes.unwrap_or_default());
        };
        part(Some(volume));
        part(Some(location.path.as_bytes()));
        part(location.member.as_ref().map(|m| &*m.0));
        part(version.size.map(u64::to_le_bytes).as_ref().map(|b| &b[..]));
        part(
            version
                .mtime_ns
                .map(i64::to_le_bytes)
                .as_ref()
                .map(|b| &b[..]),
        );
        part(version.etag.as_ref().map(|e| e.as_bytes()));
        let mut key = [0; 16];
        key.copy_from_slice(&hasher.finalize().as_bytes()[..16]);
        Self(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(volume: &str, path: &str, version: &Version) -> SourceKey {
        let location = Location {
            place: PlaceId::LOCAL,
            path: VPath::local(path),
            member: None,
        };
        SourceKey::new(volume.as_bytes(), &location, version)
    }

    #[test]
    fn keys_change_with_every_part() {
        let version = Version {
            size: Some(1),
            ..Version::default()
        };
        let changed = Version {
            mtime_ns: Some(1),
            ..Version::default()
        };
        let base = key("ab", "c", &version);
        assert_eq!(base, key("ab", "c", &version));
        assert_ne!(base, key("a", "bc", &version));
        assert_ne!(base, key("ab", "c", &changed));
        assert_ne!(base, key("ab", "c", &Version::default()));
    }

    #[test]
    fn remote_paths_keep_their_bytes() {
        let path = VPath::remote(*b"a/\xff.jpg");
        assert_eq!(path.as_bytes(), b"a/\xff.jpg");
        assert_eq!(path.to_string_lossy(), "a/\u{fffd}.jpg");
        assert_eq!(path.as_local(), None);
    }
}
