//! What the listing and the decoders need from a place. Local disks implement it directly, servers
//! through [`crate::RemoteStorage`].

use std::borrow::Cow;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;

use bytes::Bytes;
use fm_core::{
    ByteSource, Cancel, EntryFlags, Location, MediaKind, PlaceId, VPath, Version, VfsError,
    VfsErrorKind,
};

/// The reading half of `Storage` in 01 section 10.1, as blocking calls. They run on listing and
/// decode threads, never on the interface thread.
pub trait Storage: Send + Sync {
    fn place(&self) -> PlaceId;

    fn caps(&self) -> Caps;

    /// Gives the entries of one folder to `page` as they arrive, in any order. Ends early with the
    /// error of `page`, or with `Cancelled` soon after `cancel` fires.
    fn list(
        &self,
        folder: &VPath,
        opts: ListOpts,
        cancel: &Cancel,
        page: &mut dyn FnMut(ListPage) -> Result<(), VfsError>,
    ) -> Result<(), VfsError>;

    /// What was in a folder the last time, without asking the server.
    fn known_list(&self, _folder: &VPath) -> Option<Vec<Entry>> {
        None
    }

    /// Follows links. A link that leads nowhere has neither size nor date.
    fn stat(&self, path: &VPath, cancel: &Cancel) -> Result<Stat, VfsError>;

    /// Refuses files of more than `max_bytes`.
    fn open(
        &self,
        path: &VPath,
        max_bytes: u64,
        cancel: &Cancel,
    ) -> Result<Arc<dyn ByteSource>, VfsError>;

    /// For readers that need parts of a file: headers, EXIF, archives and films. Reads nothing in
    /// advance. `known` is the version from a listing and saves a request.
    fn open_ranged(
        &self,
        path: &VPath,
        _known: Option<&Version>,
        cancel: &Cancel,
    ) -> Result<Arc<dyn ByteSource>, VfsError> {
        self.open(path, u64::MAX, cancel)
    }

    /// A small picture file that a server has made of a file or folder, with a long edge of about
    /// `edge`. `Unsupported` when it has none. Then the caller decides whether the file itself is
    /// worth its bytes.
    fn server_thumb(
        &self,
        _path: &VPath,
        _kind: MediaKind,
        _edge: u32,
        _cancel: &Cancel,
    ) -> Result<Bytes, VfsError> {
        Err(VfsErrorKind::Unsupported.into())
    }

    /// Many of them for files of one folder with one request. Calls `each` with the place of a name
    /// in `names`. Names that it is not called for need `server_thumb`, also after an error.
    fn server_thumbs(
        &self,
        _folder: &VPath,
        _names: &[Name],
        _edge: u32,
        _cancel: &Cancel,
        _each: &mut dyn FnMut(usize, Bytes),
    ) -> Result<(), VfsError> {
        Err(VfsErrorKind::Unsupported.into())
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Caps {
    /// `list` gives sizes and dates at no extra cost, so nobody has to ask for them.
    pub stats_in_list: bool,
    /// `A.jpg` and `a.jpg` are usually the same file.
    pub ignores_case: bool,
    /// Any part of a file can be read without the bytes before it.
    pub range_read: bool,
    /// The server makes thumbnails.
    pub server_thumbs: bool,
    /// A changed file gets another date, so size and date name a version between two sessions.
    pub stable_mtime: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ListOpts {
    /// Sizes and dates are needed at once, also when each costs a request.
    pub stats: bool,
}

#[derive(Clone, Debug, Default)]
pub struct ListPage {
    pub entries: Vec<Entry>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Entry {
    pub name: Name,
    pub stat: Stat,
}

/// What a place knows about a file without reading it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Stat {
    pub kind: MediaKind,
    /// `None` for folders.
    pub size: Option<u64>,
    /// Nanoseconds since 1970 in UTC.
    pub mtime_ns: Option<i64>,
    pub flags: EntryFlags,
}

impl Stat {
    /// False for entries of a `list` without sizes and dates, whose flags may lack some too.
    pub(crate) fn is_complete(&self) -> bool {
        self.size.is_some() || self.mtime_ns.is_some()
    }
}

/// The name of an entry without its folder.
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub enum Name {
    Text(String),
    /// A local name that is not Unicode.
    Native(OsString),
    /// A name on a server that is not Unicode.
    Bytes(Vec<u8>),
}

impl Name {
    /// For display. Bytes that are not Unicode are replaced.
    pub fn display(&self) -> Cow<'_, str> {
        match self {
            Self::Text(name) => Cow::Borrowed(name),
            Self::Native(name) => name.to_string_lossy(),
            Self::Bytes(name) => String::from_utf8_lossy(name),
        }
    }
}

impl From<OsString> for Name {
    fn from(name: OsString) -> Self {
        name.into_string().map_or_else(Self::Native, Self::Text)
    }
}

impl From<&[u8]> for Name {
    fn from(name: &[u8]) -> Self {
        match std::str::from_utf8(name) {
            Ok(name) => Self::Text(name.to_owned()),
            Err(_) => Self::Bytes(name.to_owned()),
        }
    }
}

pub(crate) fn join(folder: &VPath, name: &Name) -> VPath {
    match (folder.as_local(), name) {
        (Some(folder), Name::Native(name)) => VPath::local(folder.join(name)),
        (Some(_), name) => join_text(folder, &name.display()),
        (None, Name::Bytes(name)) => join_bytes(folder, name),
        (None, name) => join_text(folder, &name.display()),
    }
}

/// Something in a folder, by its name.
pub fn child(folder: &VPath, name: &str) -> VPath {
    join_text(folder, name)
}

pub(crate) fn join_text(folder: &VPath, name: &str) -> VPath {
    match folder.as_local() {
        Some(folder) => VPath::local(folder.join(name)),
        None => join_bytes(folder, name.as_bytes()),
    }
}

fn join_bytes(folder: &VPath, name: &[u8]) -> VPath {
    let mut path = folder.as_bytes().to_vec();
    if path.last().is_some_and(|last| *last != b'/') {
        path.push(b'/');
    }
    path.extend(name);
    VPath::remote(path)
}

/// Folder and name, when `join` makes the same path of them again.
pub(crate) fn split(location: &Location) -> Option<(VPath, Name)> {
    let Location {
        path, member: None, ..
    } = location
    else {
        return None;
    };
    let parts = match path.as_local() {
        Some(local) => (
            VPath::local(PathBuf::from(local.parent()?)),
            local.file_name()?.to_owned().into(),
        ),
        None => {
            let bytes = path.as_bytes();
            let at = bytes.iter().rposition(|b| *b == b'/');
            let (folder, name) = match at {
                Some(0) => (&bytes[..1], &bytes[1..]),
                Some(at) => (&bytes[..at], &bytes[at + 1..]),
                None => (&bytes[..0], bytes),
            };
            (VPath::remote(folder), Name::from(name))
        }
    };
    (join(&parts.0, &parts.1) == *path).then_some(parts)
}

/// Whether `path` is somewhere below `folder`.
pub(crate) fn is_below(path: &VPath, folder: &VPath) -> bool {
    match (path.as_local(), folder.as_local()) {
        (Some(path), Some(folder)) => path.starts_with(folder),
        (None, None) => path
            .as_bytes()
            .strip_prefix(folder.as_bytes())
            .is_some_and(|rest| rest.starts_with(b"/") || folder.as_bytes().ends_with(b"/")),
        _ => false,
    }
}

/// A file of `place` that is not inside an archive.
pub(crate) fn is_plain(location: &Location, place: PlaceId) -> bool {
    location.place == place && location.member.is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(path: VPath) -> Location {
        Location {
            place: PlaceId::LOCAL,
            path,
            member: None,
        }
    }

    #[test]
    fn a_path_is_split_and_joined() {
        for path in ["a.jpg", "b/a.jpg", "/a.jpg", "/b/c/ü 1.jpg"] {
            for path in [VPath::local(path), VPath::remote(path)] {
                let (folder, name) = split(&at(path.clone())).unwrap();
                assert_eq!(join(&folder, &name), path);
            }
        }
        assert_eq!(split(&at(VPath::local(".."))), None);
        let odd = VPath::remote(*b"b/\xff.jpg");
        let (folder, name) = split(&at(odd.clone())).unwrap();
        assert_eq!(name, Name::Bytes(b"\xff.jpg".to_vec()));
        assert_eq!(join(&folder, &name), odd);
    }

    #[test]
    fn a_folder_does_not_hold_its_namesakes() {
        for make in [
            (|path: &str| VPath::local(path)) as fn(&str) -> VPath,
            |path| VPath::remote(path),
        ] {
            assert!(is_below(&make("a/b/c"), &make("a/b")));
            assert!(!is_below(&make("a/bc"), &make("a/b")));
        }
    }
}
