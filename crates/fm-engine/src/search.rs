//! Names in all saved places at once. Each place has a thread of its own, so a slow one holds up
//! nobody. A server with an index is asked once, and the folders of the others are walked.

use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

use fm_config::Connection;
use fm_core::{Cancel, EntryFlags, Location, MediaKind, VPath, VfsError, VfsErrorKind};
use fm_vfs::{Entry, Name, RemoteStorage};

use crate::remotes::Servers;

/// Of one place. Nobody reads further.
const MOST: usize = 500;
/// Folders that are read at the same time in one place.
const READERS: usize = 4;
/// Folders of one place, so that a disk with everything on it comes to an end.
const FOLDERS: usize = 100_000;
/// How far below the first folder a server is asked for an index.
const INDEXED: usize = 1;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SearchHit {
    pub name: String,
    /// The name of the place and the folder in it.
    pub place: String,
    /// The address of the file, or of its folder when the viewer does not show such files.
    pub open: String,
    pub is_folder: bool,
}

pub enum SearchNews {
    Found(Vec<SearchHit>),
    /// A place could not be searched to its end.
    Failed {
        place: String,
        /// The address of its first folder.
        open: String,
        error: VfsError,
    },
}

/// Goes on until it is dropped or every place has answered.
pub struct Search {
    news: Receiver<SearchNews>,
    left: Arc<AtomicUsize>,
    cancel: Cancel,
}

impl Search {
    /// What came since the last call.
    pub fn news(&self) -> Vec<SearchNews> {
        self.news.try_iter().collect()
    }

    /// Ask before [`Search::news`], or the last answer could be missed.
    pub fn is_over(&self) -> bool {
        self.left.load(Ordering::Acquire) == 0
    }
}

impl Drop for Search {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// Every word has to be in the name.
#[derive(Clone)]
struct Words(Vec<String>);

impl Words {
    fn new(text: &str) -> Self {
        Self(
            text.to_lowercase()
                .split_whitespace()
                .map(str::to_owned)
                .collect(),
        )
    }

    fn fit(&self, name: &str) -> bool {
        let name = name.to_lowercase();
        self.0.iter().all(|word| name.contains(word))
    }
}

/// One place that is searched.
struct Walk {
    servers: Servers,
    storage: Arc<RemoteStorage>,
    root: Location,
    title: String,
    words: Words,
    cancel: Cancel,
    news: Sender<SearchNews>,
    wake: Arc<dyn Fn() + Send + Sync>,
    found: AtomicUsize,
}

impl Servers {
    /// Looks in all saved places. `wake` is called from other threads when there is news.
    pub fn search(&self, text: &str, wake: Arc<dyn Fn() + Send + Sync>) -> Result<Search, String> {
        let words = Words::new(text);
        let places = if words.0.is_empty() {
            Vec::new()
        } else {
            self.list()?
        };
        let (news, inbox) = channel();
        let left = Arc::new(AtomicUsize::new(places.len()));
        let search = Search {
            news: inbox,
            left: Arc::clone(&left),
            cancel: Cancel::new(),
        };
        for connection in places {
            let (servers, words) = (self.clone(), words.clone());
            let (news, wake) = (news.clone(), Arc::clone(&wake));
            let (cancel, left) = (search.cancel.clone(), Arc::clone(&left));
            let work = {
                let left = Arc::clone(&left);
                move || {
                    let done = look_in(&servers, &connection, words, &cancel, &news, &wake);
                    if let Err(error) = done
                        && error.kind != VfsErrorKind::Cancelled
                    {
                        tracing::info!(%error, "a place was not searched");
                        let folder = crate::remotes::first_folder(&connection);
                        let _ = news.send(SearchNews::Failed {
                            place: connection.to_string(),
                            open: connection.url(folder.as_bytes()),
                            error,
                        });
                    }
                    left.fetch_sub(1, Ordering::Release);
                    if !cancel.is_cancelled() {
                        wake();
                    }
                }
            };
            if let Err(error) = thread::Builder::new().name("search".into()).spawn(work) {
                tracing::warn!(%error, "cannot search a place");
                left.fetch_sub(1, Ordering::Release);
            }
        }
        Ok(search)
    }
}

fn look_in(
    servers: &Servers,
    connection: &Connection,
    words: Words,
    cancel: &Cancel,
    news: &Sender<SearchNews>,
    wake: &Arc<dyn Fn() + Send + Sync>,
) -> Result<(), VfsError> {
    let folder = crate::remotes::first_folder(connection);
    let root = servers.at(&connection.url(folder.as_bytes()));
    let root = root.ok_or(VfsErrorKind::NameNotAllowed)?;
    let storage = servers.0.storage_of(&root).ok_or(VfsErrorKind::Offline)?;
    let walk = Walk {
        servers: servers.clone(),
        storage,
        root,
        title: connection.to_string(),
        words,
        cancel: cancel.clone(),
        news: news.clone(),
        wake: Arc::clone(wake),
        found: AtomicUsize::new(0),
    };
    walk.run()
}

impl Walk {
    fn check(&self) -> Result<(), VfsError> {
        if self.cancel.is_cancelled() {
            return Err(VfsErrorKind::Cancelled.into());
        }
        Ok(())
    }

    /// One level after the other, so that what is near comes first.
    fn run(&self) -> Result<(), VfsError> {
        let mut level = vec![self.root.path.clone()];
        let mut seen = 0;
        for depth in 0.. {
            seen += level.len();
            if level.is_empty() || seen > FOLDERS || self.found.load(Ordering::Relaxed) >= MOST {
                break;
            }
            let next = Mutex::new(Vec::new());
            let (at, failed) = (AtomicUsize::new(0), Mutex::new(None));
            let read = || {
                while let Some(folder) = level.get(at.fetch_add(1, Ordering::Relaxed)) {
                    if self.cancel.is_cancelled() {
                        return;
                    }
                    match self.folder(folder, depth) {
                        Ok(below) => lock(&next).extend(below),
                        // One closed folder says nothing about the others.
                        Err(error) => {
                            tracing::debug!(%error, "a folder is not searched");
                            lock(&failed).get_or_insert(error);
                        }
                    }
                }
            };
            thread::scope(|scope| {
                for _ in 1..READERS.min(level.len()) {
                    scope.spawn(read);
                }
                read();
            });
            self.check()?;
            if let Some(error) = lock(&failed).take()
                && (depth == 0 || error.kind == VfsErrorKind::Offline)
            {
                return Err(error);
            }
            level = std::mem::take(&mut *lock(&next));
        }
        Ok(())
    }

    /// The folders in it that still have to be read.
    fn folder(&self, folder: &VPath, depth: usize) -> Result<Vec<VPath>, VfsError> {
        if depth <= INDEXED
            && let Some(found) = self.storage.search(folder, &self.words.0, &self.cancel)?
        {
            self.tell(found);
            return Ok(Vec::new());
        }
        let mut below = Vec::new();
        let mut found = Vec::new();
        for Entry { name, stat } in self.storage.look(folder, &self.cancel)? {
            let bytes = match &name {
                Name::Text(name) => name.as_bytes(),
                Name::Bytes(name) => name,
                Name::Native(_) => continue,
            };
            let path = folder.as_bytes();
            let path = path.strip_suffix(b"/").unwrap_or(path);
            let path = VPath::remote([path, b"/", bytes].concat());
            let is_folder = stat.kind == MediaKind::Folder;
            // A link can lead back up.
            let hidden = stat.flags.intersects(EntryFlags::HIDDEN);
            if is_folder && !hidden && !stat.flags.contains(EntryFlags::SYMLINK) {
                below.push(path.clone());
            }
            found.push((path, is_folder));
        }
        self.tell(found);
        Ok(below)
    }

    fn tell(&self, found: Vec<(VPath, bool)>) {
        let mut seen = HashSet::new();
        let hits = found.into_iter().filter_map(|(path, is_folder)| {
            let hit = self.hit(&path, is_folder)?;
            seen.insert(path).then_some(hit)
        });
        let hits: Vec<_> = hits.take(MOST).collect();
        if hits.is_empty() {
            return;
        }
        self.found.fetch_add(hits.len(), Ordering::Relaxed);
        if self.news.send(SearchNews::Found(hits)).is_ok() {
            (self.wake)();
        }
    }

    fn hit(&self, path: &VPath, is_folder: bool) -> Option<SearchHit> {
        let text = path.to_string_lossy();
        let (folder, name) = text.rsplit_once('/')?;
        if !self.words.fit(name) {
            return None;
        }
        let url = |path: VPath| {
            let path = Location {
                path,
                ..self.root.clone()
            };
            self.servers.url(&path)
        };
        let mut open = url(path.clone())?;
        if is_folder {
            open.push('/');
        } else if !crate::is_remote_file(&open) {
            let end = path.as_bytes().iter().rposition(|byte| *byte == b'/')?;
            open = url(VPath::remote(path.as_bytes()[..end].to_vec()))?;
            open.push('/');
        }
        Some(SearchHit {
            name: name.to_owned(),
            place: format!("{}{folder}", self.title),
            open,
            is_folder,
        })
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_word_counts_and_their_case_does_not() {
        let words = Words::new(" Lisbon  25 ");
        assert!(words.fit("2025 LISBON.jpg"));
        assert!(!words.fit("Lisbon.jpg"));
    }
}
