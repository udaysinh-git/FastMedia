//! The folders below a place in the sidebar.
//!
//! All windows share the tree. A folder is listed on a thread when it opens, and what was there
//! before stays until the answer comes.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};

use fm_core::Cancel;
use fm_engine::Engine;

use super::{trail, wake};
use crate::args::remote_url;
use crate::startup::spawn;

/// Which path or address it is, whatever its spelling.
pub(crate) fn key(folder: &Path) -> Arc<str> {
    let text = folder.to_string_lossy();
    if remote_url(folder).is_some() || !cfg!(windows) {
        text.trim_end_matches('/').into()
    } else {
        let text = text.replace('/', "\\").to_lowercase();
        text.trim_end_matches('\\').into()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Folder {
    pub path: PathBuf,
    pub key: Arc<str>,
    pub name: Arc<str>,
}

impl Folder {
    pub fn new(path: PathBuf, name: &str) -> Self {
        Self {
            key: key(&path),
            name: name.into(),
            path,
        }
    }
}

/// From the disk or the server to the folder itself.
pub(crate) fn way(folder: &Path) -> Vec<Folder> {
    let trail = trail(folder).into_iter().rev();
    trail.map(|(name, path)| Folder::new(path, &name)).collect()
}

#[derive(Default)]
struct Tree {
    /// By the place at the top, since a folder can be below several.
    open: HashMap<Arc<str>, HashSet<Arc<str>>>,
    below: HashMap<Arc<str>, Below>,
}

#[derive(Default)]
struct Below {
    folders: Arc<[Folder]>,
    is_listed: bool,
    is_loading: bool,
    /// Asked for while it was listed, which may have been past that place.
    again: bool,
}

static TREE: LazyLock<Mutex<Tree>> = LazyLock::new(Mutex::default);

fn tree() -> MutexGuard<'static, Tree> {
    TREE.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Caret {
    /// Nothing is inside.
    None,
    Closed,
    Open,
}

/// One row of the sidebar.
#[derive(Clone, Debug)]
pub(crate) struct Line {
    pub folder: Folder,
    pub depth: usize,
    pub caret: Caret,
    /// Open, and nobody has listed it: its drive has come back.
    pub is_unknown: bool,
}

/// The rows below and with `top`. `way` leads to the folder in the browser: its folders are there
/// even when they are hidden ones.
pub(crate) fn lines(place: &str, top: &Folder, way: &[Folder]) -> Vec<Line> {
    let tree = tree();
    let mut lines = Vec::new();
    let none = HashSet::new();
    let open = tree.open.get(place).unwrap_or(&none);
    tree.walk(open, top, 0, way, &mut lines);
    lines
}

impl Tree {
    fn walk(
        &self,
        open: &HashSet<Arc<str>>,
        folder: &Folder,
        depth: usize,
        way: &[Folder],
        lines: &mut Vec<Line>,
    ) {
        let below = self.below.get(&folder.key).filter(|below| below.is_listed);
        let at = way.iter().position(|step| step.key == folder.key);
        let next = at.and_then(|at| way.get(at + 1));
        let next = next.filter(|next| {
            below.is_some_and(|below| below.folders.iter().all(|known| known.key != next.key))
        });
        let caret = if open.contains(&folder.key) {
            Caret::Open
        } else {
            Caret::Closed
        };
        let is_empty = below.is_some_and(|below| below.folders.is_empty()) && next.is_none();
        lines.push(Line {
            folder: folder.clone(),
            depth,
            caret: if is_empty { Caret::None } else { caret },
            is_unknown: caret == Caret::Open && !self.below.contains_key(&folder.key),
        });
        let Some(below) = below.filter(|_| caret == Caret::Open) else {
            return;
        };
        for inside in below.folders.iter().chain(next) {
            self.walk(open, inside, depth + 1, way, lines);
        }
    }
}

/// Opens a folder below a place and lists it.
pub(crate) fn open(engine: &Engine, place: &str, folder: &Folder, again: bool) {
    let mut all = tree();
    let open = all.open.entry(place.into()).or_default();
    let is_new = open.insert(Arc::clone(&folder.key));
    let below = all.below.get(&folder.key);
    let is_known = below.is_some_and(|below| below.is_listed || below.is_loading);
    drop(all);
    if !is_known || again && is_new {
        list(engine, folder);
    }
}

pub(crate) fn close(place: &str, folder: &Folder) {
    if let Some(open) = tree().open.get_mut(place) {
        open.remove(&folder.key);
    }
}

/// The folder in the browser has changed.
pub(crate) fn refresh(engine: &Engine, folder: &Folder) {
    let is_listed = tree().below.get(&folder.key).is_some_and(|it| it.is_listed);
    if is_listed {
        list(engine, folder);
    }
}

/// What was below drives that are gone.
pub(super) fn forget(drives: &[PathBuf]) {
    let drives: Vec<_> = drives.iter().map(|drive| key(drive)).collect();
    let is_on = |folder: &str, drive: &str| {
        let rest = folder.strip_prefix(drive);
        rest.is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '\\']))
    };
    let is_there = |folder: &str| !drives.iter().any(|drive| is_on(folder, drive));
    tree().below.retain(|folder, _| is_there(folder));
}

fn list(engine: &Engine, folder: &Folder) {
    let mut all = tree();
    let below = all.below.entry(Arc::clone(&folder.key)).or_default();
    if std::mem::replace(&mut below.is_loading, true) {
        below.again = true;
        return;
    }
    drop(all);
    let (engine, folder) = (engine.clone(), folder.clone());
    let key = Arc::clone(&folder.key);
    let started = spawn("tree", move || {
        while !list_once(&engine, &folder) {}
        wake();
    });
    if let Err(error) = started {
        tracing::warn!(%error, "cannot list a folder of the sidebar");
        tree().below.remove(&key);
    }
}

/// False when it has to be done again.
fn list_once(engine: &Engine, folder: &Folder) -> bool {
    let found = engine.folders_in(&folder.path, &Cancel::default());
    let folders = found.map(|paths| {
        let named = paths.into_iter().map(|path| {
            let name = trail(&path).into_iter().next();
            let name = name.map(|(name, _)| name).unwrap_or_default();
            Folder::new(path, &name)
        });
        named.collect()
    });
    let mut all = tree();
    // Its drive may be gone by now.
    let Some(below) = all.below.get_mut(&folder.key) else {
        return true;
    };
    if std::mem::take(&mut below.again) {
        return false;
    }
    below.is_loading = false;
    match folders {
        Ok(folders) => {
            below.folders = folders;
            below.is_listed = true;
        }
        Err(error) => {
            tracing::debug!(%error, "cannot list a folder of the sidebar");
            // The next click on its caret tries again.
            below.is_listed = false;
            for open in all.open.values_mut() {
                open.remove(&folder.key);
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn below(tree: &mut Tree, folder: &str, inside: &[&str]) {
        let folders = inside
            .iter()
            .map(|path| way(Path::new(path)).pop().unwrap());
        let below = Below {
            folders: folders.collect(),
            is_listed: true,
            ..Below::default()
        };
        tree.below.insert(key(Path::new(folder)), below);
    }

    #[test]
    fn open_folders_show_what_is_inside() {
        let mut all = Tree::default();
        below(&mut all, "sftp://nas/", &["sftp://nas/a/", "sftp://nas/b/"]);
        below(&mut all, "sftp://nas/a/", &[]);
        below(&mut all, "sftp://nas/b/", &["sftp://nas/b/c%20d/"]);
        let open = ["sftp://nas", "sftp://nas/a", "sftp://nas/b"];
        let open = open.into_iter().map(Arc::from).collect();
        let rows = |tree: &Tree, to: &str| {
            let way = way(Path::new(to));
            let mut lines = Vec::new();
            tree.walk(&open, &way[0], 0, &way, &mut lines);
            let rows = lines.into_iter();
            rows.map(|line| (line.folder.name.to_string(), line.depth, line.caret))
                .collect::<Vec<_>>()
        };
        let row = |name: &str, depth, caret| (name.to_owned(), depth, caret);
        let mut wanted = vec![
            row("nas", 0, Caret::Open),
            row("a", 1, Caret::None),
            row("b", 1, Caret::Open),
            row("c d", 2, Caret::Closed),
        ];
        assert_eq!(rows(&all, "sftp://nas/b/"), wanted);
        // A hidden folder shows while the browser is inside.
        wanted[1].2 = Caret::Open;
        wanted.insert(2, row(".h", 2, Caret::Closed));
        assert_eq!(rows(&all, "sftp://nas/a/.h/x/"), wanted);
        all.below.clear();
        assert_eq!(rows(&all, "sftp://nas/").len(), 1);
    }

    #[test]
    fn a_path_has_one_key() {
        let same = |a: &str, b: &str| key(Path::new(a)) == key(Path::new(b));
        assert!(same("sftp://nas/a/", "sftp://nas/a"));
        assert!(!same("sftp://nas/a", "sftp://nas/A"));
        assert_eq!(same("C:\\Users\\", "c:/users"), cfg!(windows));
    }
}
