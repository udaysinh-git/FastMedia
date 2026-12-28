//! Which disk a path is on, for keys that have to outlive a change of its letter.
//!
//! Only the system knows. The program hands in how to ask it with [`set_volumes`], and without that
//! every disk counts as a fixed one.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::VPath;

/// The disk of a path.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum Volume {
    /// Always at the same place, or nothing is known about it.
    #[default]
    Fixed,
    /// Comes and goes, and may be at another place the next time.
    Removable {
        /// Tells it from other disks wherever it is.
        id: String,
        root: PathBuf,
    },
    /// A folder of another computer.
    Network {
        /// The same from every letter, such as `\\server\photos`.
        name: PathBuf,
        root: PathBuf,
    },
}

type Look = fn(&Path) -> Volume;

static LOOK: OnceLock<Look> = OnceLock::new();

/// How to find the disk of an absolute path. Only the first call counts. `look` is asked often and
/// from any thread, so it has to keep its answers for a while.
pub fn set_volumes(look: Look) {
    // A second program in the same process brings the same function.
    let _ = LOOK.set(look);
}

impl Volume {
    pub fn of(path: &Path) -> Self {
        LOOK.get().map_or_else(Self::default, |look| look(path))
    }

    /// The path in a form that stays the same when the disk gets another letter or mount point.
    /// Only for keys: it does not open. That of a fixed disk is the path itself.
    pub fn lasting(&self, path: &Path) -> VPath {
        match self {
            Self::Fixed => VPath::local(path),
            Self::Removable { id, root } => match path.strip_prefix(root) {
                Ok(rest) => {
                    let mut key = format!("volume {id}/").into_bytes();
                    key.extend(rest.as_os_str().as_encoded_bytes());
                    VPath::remote(key)
                }
                Err(_) => VPath::local(path),
            },
            Self::Network { name, root } => match path.strip_prefix(root) {
                Ok(rest) => VPath::local(name.join(rest).components().collect::<PathBuf>()),
                Err(_) => VPath::local(path),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_disk_keeps_its_keys_at_another_place() {
        let stick = |root: &str| Volume::Removable {
            id: "1a2b".into(),
            root: root.into(),
        };
        let first = stick("/media/a").lasting(Path::new("/media/a/2024/x.jpg"));
        let second = stick("/media/b").lasting(Path::new("/media/b/2024/x.jpg"));
        assert_eq!(first.as_bytes(), second.as_bytes());
        let other = Volume::Removable {
            id: "3c".into(),
            root: "/media/a".into(),
        };
        let other = other.lasting(Path::new("/media/a/2024/x.jpg"));
        assert_ne!(first.as_bytes(), other.as_bytes());

        let share = Volume::Network {
            name: "/server/photos".into(),
            root: "/z".into(),
        };
        let path = share.lasting(Path::new("/z/2024"));
        assert_eq!(path, VPath::local(Path::new("/server/photos").join("2024")));
        assert_eq!(
            share.lasting(Path::new("/z")),
            VPath::local("/server/photos")
        );
        let fixed = Path::new("/home/me");
        assert_eq!(Volume::Fixed.lasting(fixed), VPath::local(fixed));
    }
}
