//! ZIP and TAR files as folders. A path goes on behind the name of the archive, as in
//! `photos/2024.zip/july/a.jpg`. Only the directory and the wanted file are read. Nothing in an
//! archive is ever changed.

mod tar;
mod unpack;
mod zip;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use fm_core::{
    ByteSource, Cancel, Cause, EntryFlags, MediaKind, MemorySource, VPath, Version, VfsError,
    VfsErrorKind,
};

use crate::storage::{Entry, Name, Stat};
use unpack::{Part, Unpacked};

/// Directories that are kept.
const KEPT: usize = 8;
/// Larger files are read piece by piece.
const WHOLE: u64 = 64 << 20;
const STEP: usize = 4 << 20;
/// Members of one archive. Each takes about 200 bytes here.
const MOST: usize = 1_000_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Packing {
    Stored,
    Deflated,
    /// Another method, or with a password.
    Closed,
}

#[derive(Clone, Debug)]
struct Member {
    /// With `/` between the folders.
    name: String,
    is_folder: bool,
    /// Of the header before the file for ZIP, of the file itself for TAR.
    offset: u64,
    packed: u64,
    size: u64,
    crc: Option<u32>,
    packing: Packing,
    seconds: Option<i64>,
}

/// What a name stands for. A file is a place in `members`.
#[derive(Clone, Copy)]
enum Kind {
    Folder,
    File(usize),
}

enum Node {
    Folder(Vec<(String, Kind)>),
    File(usize),
}

/// An archive with its directory in memory.
pub(crate) struct Archive {
    file: Arc<dyn ByteSource>,
    version: Version,
    is_zip: bool,
    members: Vec<Member>,
    /// By the path without a slash at either end. The top is empty.
    nodes: HashMap<String, Node>,
}

/// Where a path goes into an archive: the length of the part before, and the part inside.
/// `is_folder` also takes the archive itself, as its top folder.
pub(crate) fn split(path: &VPath, is_folder: bool) -> Option<(VPath, String)> {
    let is_local = path.as_local().is_some();
    let is_slash = |byte: u8| byte == b'/' || cfg!(windows) && is_local && byte == b'\\';
    let bytes = path.as_bytes();
    let mut start = 0;
    let mut end = 0;
    while end <= bytes.len() {
        if end < bytes.len() && !is_slash(bytes[end]) {
            end += 1;
            continue;
        }
        let name = &bytes[start..end];
        if is_archive(name) {
            let inner = String::from_utf8_lossy(&bytes[end..]);
            let inner = inner.replace('\\', if is_local && cfg!(windows) { "/" } else { "\\" });
            let inner = inner.trim_matches('/').to_owned();
            if inner.is_empty() && !is_folder {
                return None;
            }
            let archive = std::str::from_utf8(&bytes[..end]);
            let archive = match archive {
                Ok(text) if is_local => VPath::local(text),
                _ if is_local => return None,
                _ => VPath::remote(&bytes[..end]),
            };
            return Some((archive, inner));
        }
        end += 1;
        start = end;
    }
    None
}

/// The endings that open as folders. A comic is a book.
pub fn is_archive(name: &[u8]) -> bool {
    let end = name.len().checked_sub(4).filter(|end| *end > 0);
    end.is_some_and(|end| {
        name[end..].eq_ignore_ascii_case(b".zip") || name[end..].eq_ignore_ascii_case(b".tar")
    })
}

/// Without a way out of the archive: no empty parts, no `..`, no drive.
fn tidy(name: &str) -> Option<String> {
    let parts = name.split(['/', '\\']);
    let parts: Vec<&str> = parts.filter(|part| !matches!(*part, "" | ".")).collect();
    let is_bad = |part: &&str| *part == ".." || part.contains('\0');
    (!parts.is_empty() && !parts.iter().any(is_bad)).then(|| parts.join("/"))
}

fn damaged() -> VfsError {
    Cause::Archive.error(VfsErrorKind::Other)
}

/// All bytes. A file that ends before is damaged.
fn read(
    file: &dyn ByteSource,
    mut offset: u64,
    mut to: &mut [u8],
    cancel: &Cancel,
) -> Result<(), VfsError> {
    while !to.is_empty() {
        if cancel.is_cancelled() {
            return Err(VfsErrorKind::Cancelled.into());
        }
        let count = file.read_at(offset, to, cancel)?;
        if count == 0 {
            return Err(damaged());
        }
        offset += count as u64;
        to = &mut to[count..];
    }
    Ok(())
}

impl Archive {
    pub fn read(
        file: Arc<dyn ByteSource>,
        version: Version,
        cancel: &Cancel,
    ) -> Result<Self, VfsError> {
        let len = file.len().ok_or_else(damaged)?;
        let is_tar = tar::is_one(&*file, len, cancel)?;
        let members = if is_tar {
            tar::members(&*file, len, cancel)?
        } else {
            zip::members(&*file, len, cancel)?
        };
        let mut nodes = HashMap::from([(String::new(), Node::Folder(Vec::new()))]);
        for (index, member) in members.iter().enumerate() {
            let node = if member.is_folder {
                Kind::Folder
            } else {
                Kind::File(index)
            };
            add(&mut nodes, &member.name, node);
        }
        Ok(Self {
            file,
            version,
            is_zip: !is_tar,
            members,
            nodes,
        })
    }

    fn stat_of(&self, name: &str, node: Kind) -> Stat {
        let mut flags = EntryFlags::empty();
        flags.set(
            EntryFlags::HIDDEN,
            name.starts_with('.') || name == "__MACOSX",
        );
        let (kind, size, mtime_ns) = match node {
            Kind::Folder => (MediaKind::Folder, None, None),
            Kind::File(index) => {
                let version = self.version_of(index);
                (MediaKind::from_name(name), version.size, version.mtime_ns)
            }
        };
        Stat {
            kind,
            size,
            mtime_ns,
            flags,
        }
    }

    fn version_of(&self, index: usize) -> Version {
        let member = &self.members[index];
        let seconds = member.seconds.and_then(|s| s.checked_mul(1_000_000_000));
        Version {
            size: Some(member.size),
            mtime_ns: seconds.or(self.version.mtime_ns),
            etag: None,
        }
    }

    pub fn list(&self, folder: &str) -> Result<Vec<Entry>, VfsError> {
        match self.nodes.get(folder) {
            Some(Node::Folder(entries)) => Ok(entries
                .iter()
                .map(|(name, node)| Entry {
                    name: Name::Text(name.clone()),
                    stat: self.stat_of(name, *node),
                })
                .collect()),
            Some(Node::File(_)) => Err(VfsErrorKind::NotAFolder.into()),
            None => Err(VfsErrorKind::NotFound.into()),
        }
    }

    pub fn stat(&self, path: &str) -> Result<Stat, VfsError> {
        let node = match self.nodes.get(path) {
            Some(Node::Folder(_)) => Kind::Folder,
            Some(Node::File(index)) => Kind::File(*index),
            None => return Err(VfsErrorKind::NotFound.into()),
        };
        Ok(self.stat_of(path.rsplit('/').next().unwrap_or(path), node))
    }

    /// One file as `Storage::open` gives it, in memory unless it is a large one.
    pub fn open_whole(
        &self,
        path: &str,
        max_bytes: u64,
        cancel: &Cancel,
    ) -> Result<Arc<dyn ByteSource>, VfsError> {
        let file = self.open(path, cancel)?;
        let size = file.len().unwrap_or_default();
        if size > max_bytes {
            return Err(VfsErrorKind::TooLarge.into());
        }
        if size > WHOLE {
            return Ok(file);
        }
        // Not all of it at once, since a damaged directory can name any size.
        let mut bytes = Vec::new();
        while (bytes.len() as u64) < size {
            let there = bytes.len();
            bytes.resize(there + STEP.min(size as usize - there), 0);
            read(&*file, there as u64, &mut bytes[there..], cancel)?;
        }
        let version = file.version().clone();
        Ok(Arc::new(MemorySource::new(bytes).with_version(version)))
    }

    /// One file, of which nothing is unpacked yet.
    pub fn open(&self, path: &str, cancel: &Cancel) -> Result<Arc<dyn ByteSource>, VfsError> {
        let index = match self.nodes.get(path) {
            Some(Node::File(index)) => *index,
            Some(Node::Folder(_)) => return Err(VfsErrorKind::IsAFolder.into()),
            None => return Err(VfsErrorKind::NotFound.into()),
        };
        let member = &self.members[index];
        let offset = if self.is_zip {
            zip::data_of(&*self.file, member.offset, cancel)?
        } else {
            member.offset
        };
        let part = Part {
            file: Arc::clone(&self.file),
            offset,
            len: member.packed,
            version: self.version_of(index),
        };
        match member.packing {
            Packing::Stored => Ok(Arc::new(part)),
            Packing::Deflated => Ok(Arc::new(Unpacked::new(part, member.size, member.crc))),
            Packing::Closed => Err(VfsErrorKind::Unsupported.into()),
        }
    }
}

/// Puts one entry in, with the folders above it that have none of their own.
fn add(nodes: &mut HashMap<String, Node>, path: &str, node: Kind) {
    let is_known = |nodes: &HashMap<String, Node>| match (nodes.get(path), node) {
        (Some(_), Kind::Folder) => true,
        (Some(Node::Folder(_)), Kind::File(_)) => true,
        _ => false,
    };
    if is_known(nodes) {
        return;
    }
    let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
    if !folder.is_empty() {
        add(nodes, folder, Kind::Folder);
    }
    let new = match node {
        Kind::Folder => Node::Folder(Vec::new()),
        Kind::File(index) => Node::File(index),
    };
    let was_there = nodes.insert(path.to_owned(), new).is_some();
    let Some(Node::Folder(entries)) = nodes.get_mut(folder) else {
        return;
    };
    if was_there {
        // The last of several files with one name counts.
        if let Some(old) = entries.iter_mut().find(|(old, _)| old == name) {
            old.1 = node;
        }
    } else {
        entries.push((name.to_owned(), node));
    }
}

/// The last archives that were open.
#[derive(Default)]
pub(crate) struct Shelf(Mutex<Vec<(VPath, Arc<Archive>)>>);

impl Shelf {
    pub fn get(
        &self,
        path: &VPath,
        version: &Version,
        cancel: &Cancel,
        open: impl FnOnce() -> Result<Arc<dyn ByteSource>, VfsError>,
    ) -> Result<Arc<Archive>, VfsError> {
        let lock = || self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let mut all = lock();
        if let Some(at) = all
            .iter()
            .position(|(known, archive)| known == path && archive.version == *version)
        {
            let found = all.remove(at);
            let archive = Arc::clone(&found.1);
            all.push(found);
            return Ok(archive);
        }
        drop(all);
        let archive = Arc::new(Archive::read(open()?, version.clone(), cancel)?);
        let mut all = lock();
        all.retain(|(known, _)| known != path);
        if all.len() >= KEPT {
            all.remove(0);
        }
        all.push((path.clone(), Arc::clone(&archive)));
        Ok(archive)
    }
}

#[cfg(test)]
mod tests;
