use std::fs::File;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use fm_core::{Cancel, DecodeError, VfsError, VfsErrorKind};

use crate::{check, max_file};

/// The files that a model names: textures, buffers and material lists.
pub trait Files: Sync {
    /// `name` is as the model has it, with `/` or `\` between folders.
    fn read(&self, name: &str) -> Result<Vec<u8>, DecodeError>;
}

/// Reads a file by its name, with `/` between folders.
pub type ReadBeside<'a> = dyn Fn(&str) -> Result<Vec<u8>, DecodeError> + Sync + 'a;

/// Files beside a model, wherever `read` finds them. They get only names that lead to no other
/// place.
pub struct Beside<'a>(pub &'a ReadBeside<'a>);

impl Files for Beside<'_> {
    fn read(&self, name: &str) -> Result<Vec<u8>, DecodeError> {
        read_named(name, self.0)
    }
}

/// Files beside a model on disk.
pub struct Folder<'a> {
    folder: PathBuf,
    cancel: &'a Cancel,
}

impl<'a> Folder<'a> {
    pub fn new(folder: impl Into<PathBuf>, cancel: &'a Cancel) -> Self {
        Self {
            folder: folder.into(),
            cancel,
        }
    }
}

impl Files for Folder<'_> {
    fn read(&self, name: &str) -> Result<Vec<u8>, DecodeError> {
        read_named(name, &|name| {
            read(&self.folder.join(name), max_file(), self.cancel)
        })
    }
}

fn read_named(name: &str, read: &ReadBeside<'_>) -> Result<Vec<u8>, DecodeError> {
    // Material lists often keep the path of the machine that wrote them. Only the name of the
    // file is of use then. It also keeps a model from naming a server.
    let name = name.trim().replace('\\', "/");
    let last = name.rsplit('/').next().unwrap_or_default();
    let is_plain = |name: &str| {
        let mut parts = Path::new(name).components();
        parts.all(|part| {
            matches!(
                part,
                Component::Normal(_) | Component::CurDir | Component::ParentDir
            )
        }) && !name.contains(':')
    };
    let mut tried = Err(VfsError::from(VfsErrorKind::NotFound).into());
    for name in [name.as_str(), last] {
        if name.is_empty() || !is_plain(name) {
            continue;
        }
        tried = read(name);
        if tried.is_ok() {
            break;
        }
    }
    tried
}

pub(crate) fn read(path: &Path, most: u64, cancel: &Cancel) -> Result<Vec<u8>, DecodeError> {
    const PIECE: u64 = 8 << 20;
    // A pipe or a device would block.
    let about = std::fs::metadata(path)?;
    if !about.is_file() {
        return Err(VfsError::from(VfsErrorKind::NotFound).into());
    }
    if about.len() > most {
        return Err(DecodeError::TooLarge {
            needed: about.len(),
            allowed: most,
        });
    }
    let mut file = File::open(path)?.take(most);
    let mut bytes = Vec::with_capacity(about.len() as usize + 1);
    loop {
        check(cancel)?;
        if file.by_ref().take(PIECE).read_to_end(&mut bytes)? == 0 {
            return Ok(bytes);
        }
    }
}
