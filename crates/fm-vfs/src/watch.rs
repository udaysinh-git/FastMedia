//! Tells when something in a folder has changed.
//!
//! The system reports every file, and a copy of 10,000 of them gives far more reports than that.
//! They are only noted here, by folder. A thread of the watcher waits until it is quiet, or for a
//! second at most, and then tells once. It is asleep while nothing happens.
//!
//! Windows holds a folder that it reports on, and then a USB disk cannot be ejected. The folders on
//! such disks are read again from time to time instead.

use std::collections::HashSet;
use std::fs;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use fm_core::{Location, PlaceId, VPath};
use notify::event::{CreateKind, EventKind, EventKindMask, ModifyKind, RenameMode};
use notify::{Config, Event, RecommendedWatcher, RecursiveMode, Watcher as _};

/// Nothing has happened for this long, so the folder is worth a look.
const QUIET: Duration = Duration::from_millis(100);
/// While it goes on and on, the folder is looked at this often.
const LONGEST: Duration = Duration::from_secs(1);
/// A folder that took longer than this to be watched can have changed in the meantime.
const SLOW: Duration = Duration::from_millis(50);
/// Between two looks at a folder that is not held.
const LOOK: Duration = Duration::from_secs(2);
/// Where a look takes long, this part of the time goes into it.
const PART: u32 = 50;
/// Folders inside a folder that are watched for their thumbnails, where each one costs the system
/// a watch of its own.
const INSIDE: usize = 512;
/// Renamed files that are told as such. The rest are a file less and a new one.
const RENAMES: usize = 10_000;

/// A folder to watch.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Watched {
    pub folder: Location,
    /// With all folders below. Else it stops at the files in the folders right inside.
    pub below: bool,
}

/// What has happened since the last time.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Changes {
    /// Something in these is different.
    pub folders: Vec<Location>,
    /// Before and after. Only those that are certain.
    pub renamed: Vec<(Location, Location)>,
}

/// Watches the folders of the open sets. The engine has one, on its own thread.
pub struct Watcher {
    inbox: Arc<Inbox>,
}

impl Watcher {
    /// `tell` gets the changes, from a thread of the watcher.
    pub fn new(tell: impl Fn(Changes) + Send + 'static) -> Self {
        let inbox = Arc::new(Inbox::default());
        let own = Arc::clone(&inbox);
        let thread = thread::Builder::new().name("watcher".into());
        if let Err(error) = thread.spawn(move || work(&own, &tell)) {
            tracing::error!(%error, "folders are not watched");
        }
        Self { inbox }
    }

    /// Replaces all folders that are watched. Empty stops watching. Returns at once. Those for which
    /// `unplugs` is true are not held open.
    pub fn watch(&mut self, folders: &[Watched], unplugs: fn(&Path) -> bool) {
        let folders = folders.iter().filter_map(|watched| {
            let path = watched.folder.path.as_local()?.to_owned();
            Some((path, watched.below))
        });
        let folders = folders.collect();
        self.inbox.state().wanted = Some(Wanted { folders, unplugs });
        self.inbox.changed.notify_one();
    }
}

impl Drop for Watcher {
    /// Does not wait for the thread, which could be waiting for a disk.
    fn drop(&mut self) {
        self.inbox.state().stop = true;
        self.inbox.changed.notify_one();
    }
}

/// Between the engine, the thread of the system and that of the watcher.
#[derive(Default)]
struct Inbox {
    state: Mutex<State>,
    changed: Condvar,
}

struct Wanted {
    folders: Vec<(PathBuf, bool)>,
    unplugs: fn(&Path) -> bool,
}

#[derive(Default)]
struct State {
    stop: bool,
    /// Not taken over yet.
    wanted: Option<Wanted>,
    watched: Vec<(PathBuf, bool)>,
    news: News,
    /// When the first and the last of the news came.
    since: Option<(Instant, Instant)>,
}

#[derive(Default)]
struct News {
    folders: HashSet<PathBuf>,
    renamed: Vec<(PathBuf, PathBuf)>,
    /// The first half of a rename whose second half comes next.
    from: Option<PathBuf>,
    /// Names that were or are now, where the system does not say which.
    names: Vec<PathBuf>,
    /// There may be a new folder.
    more_folders: bool,
}

enum Work {
    Watch(Wanted),
    Tell(News),
    /// Look at the folders that are not held.
    Look,
}

impl Inbox {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `None` at the end. `look` is the time of the next look.
    fn next(&self, look: Option<Instant>) -> Option<Work> {
        let mut state = self.state();
        loop {
            if state.stop {
                return None;
            }
            if let Some(wanted) = state.wanted.take() {
                state.watched.clone_from(&wanted.folders);
                return Some(Work::Watch(wanted));
            }
            let left = look.map(|at| at.saturating_duration_since(Instant::now()));
            if left.is_some_and(|left| left.is_zero()) {
                return Some(Work::Look);
            }
            let Some((first, last)) = state.since else {
                state = match left {
                    Some(left) => {
                        { self.changed.wait_timeout(state, left) }
                            .unwrap_or_else(PoisonError::into_inner)
                            .0
                    }
                    None => { self.changed.wait(state) }.unwrap_or_else(PoisonError::into_inner),
                };
                continue;
            };
            let due = (last + QUIET).min(first + LONGEST);
            let left = due.saturating_duration_since(Instant::now());
            if left.is_zero() {
                state.since = None;
                return Some(Work::Tell(std::mem::take(&mut state.news)));
            }
            let waited = self.changed.wait_timeout(state, left);
            state = waited.unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    /// From the thread of the system, once for each report.
    fn note(&self, event: notify::Result<Event>) {
        let mut state = self.state();
        if state.note(event) {
            let now = Instant::now();
            let first = state.since.map_or(now, |(first, _)| first);
            let is_first = state.since.replace((first, now)).is_none();
            drop(state);
            if is_first {
                self.changed.notify_one();
            }
        }
    }
}

impl State {
    /// Whether it is about one of the folders.
    fn note(&mut self, event: notify::Result<Event>) -> bool {
        let (paths, kind) = match event {
            Ok(event) if !event.need_rescan() => (event.paths, event.kind),
            Ok(event) => (event.paths, EventKind::Any),
            Err(error) => {
                tracing::debug!(%error, "a watched folder");
                (error.paths, EventKind::Any)
            }
        };
        if matches!(kind, EventKind::Access(_)) {
            return false;
        }
        if paths.is_empty() {
            // Reports were lost.
            let all = self.watched.iter().map(|(folder, _)| folder.clone());
            self.news.folders.extend(all);
            self.news.more_folders = true;
            return !self.watched.is_empty();
        }
        let mut is_ours = false;
        for path in &paths {
            is_ours |= self.changed(path);
        }
        if !is_ours {
            return false;
        }
        let news = &mut self.news;
        news.more_folders |= matches!(
            kind,
            EventKind::Any
                | EventKind::Create(CreateKind::Folder | CreateKind::Any)
                | EventKind::Modify(ModifyKind::Name(_))
        );
        if let EventKind::Modify(ModifyKind::Name(mode)) = kind
            && news.renamed.len() + news.names.len() < RENAMES
        {
            let mut paths = paths.into_iter();
            match (mode, paths.next(), paths.next()) {
                (RenameMode::Both, Some(from), Some(to)) => news.renamed.push((from, to)),
                // The two halves always come together on Windows. On Linux `Both` follows them.
                (RenameMode::From, Some(from), _) if cfg!(windows) => news.from = Some(from),
                (RenameMode::To, Some(to), _) if cfg!(windows) => {
                    let from = news.from.take();
                    news.renamed.extend(from.map(|from| (from, to)));
                }
                (RenameMode::Any, Some(name), _) => news.names.push(name),
                _ => {}
            }
        }
        true
    }

    /// Notes the folder of `path`, when it is one of those that count.
    fn changed(&mut self, path: &Path) -> bool {
        let parent = path.parent();
        let mut is_ours = false;
        for (folder, below) in &self.watched {
            let changed = if path == folder || parent == Some(folder) {
                folder
            } else if let Some(parent) = parent
                && (parent.parent() == Some(folder) || *below && parent.starts_with(folder))
            {
                parent
            } else {
                continue;
            };
            is_ours = true;
            if !self.news.folders.contains(changed) {
                self.news.folders.insert(changed.to_owned());
            }
        }
        is_ours
    }
}

fn work(inbox: &Arc<Inbox>, tell: &dyn Fn(Changes)) {
    let mut system = None;
    let mut wanted = Vec::new();
    let mut looks = Looks::default();
    while let Some(work) = inbox.next(looks.next) {
        match work {
            Work::Look => {
                let folders = looks.changed();
                if !folders.is_empty() {
                    tell(Changes {
                        folders: folders.into_iter().map(at).collect(),
                        renamed: Vec::new(),
                    });
                }
            }
            Work::Watch(Wanted { folders, unplugs }) => {
                let (free, held) = folders.into_iter().partition(|(folder, _)| unplugs(folder));
                looks.replace(free);
                wanted = held;
                if wanted.is_empty() {
                    system = None;
                    continue;
                }
                if system.is_none() {
                    system = start(inbox);
                }
                let begun = Instant::now();
                if let Some(system) = &mut system {
                    register(system, &wanted);
                }
                if begun.elapsed() > SLOW {
                    let folders = wanted.iter().map(|(folder, _)| at(folder.clone()));
                    tell(Changes {
                        folders: folders.collect(),
                        renamed: Vec::new(),
                    });
                }
            }
            Work::Tell(news) => {
                if news.more_folders
                    && watches_each()
                    && let Some(system) = &mut system
                {
                    register(system, &wanted);
                }
                tell(news.settle());
            }
        }
    }
}

/// Folders that are read from time to time.
#[derive(Default)]
struct Looks {
    /// With what was in them. `None` for one that cannot be read.
    folders: Vec<(PathBuf, Option<u64>)>,
    next: Option<Instant>,
}

impl Looks {
    /// What lies further down is not looked at.
    fn replace(&mut self, folders: Vec<(PathBuf, bool)>) {
        let old = std::mem::take(&mut self.folders);
        let folders = folders.into_iter().map(|(folder, _)| {
            let known = old.iter().find(|(known, _)| *known == folder);
            let print = known.map_or_else(|| print(&folder), |(_, print)| *print);
            (folder, print)
        });
        self.folders = folders.collect();
        self.next = (!self.folders.is_empty()).then(|| Instant::now() + LOOK);
    }

    fn changed(&mut self) -> Vec<PathBuf> {
        let begun = Instant::now();
        let mut changed = Vec::new();
        for (folder, known) in &mut self.folders {
            let now = print(folder);
            if *known != now {
                *known = now;
                changed.push(folder.clone());
            }
        }
        self.next = Some(Instant::now() + LOOK.max(begun.elapsed() * PART));
        changed
    }
}

/// Of the names, sizes and dates in a folder. The folder is closed again when this returns.
fn print(folder: &Path) -> Option<u64> {
    let mut sum = 0_u64;
    for entry in fs::read_dir(folder).ok()?.flatten() {
        let mut hasher = DefaultHasher::new();
        entry.file_name().hash(&mut hasher);
        if let Ok(about) = entry.metadata() {
            (about.len(), about.modified().ok()).hash(&mut hasher);
        }
        // In any order.
        sum = sum.wrapping_add(hasher.finish());
    }
    Some(sum)
}

/// inotify has one watch for each folder. The other systems tell about everything below at once,
/// and [`State::changed`] leaves out what is too deep.
fn watches_each() -> bool {
    cfg!(not(any(windows, target_os = "macos")))
}

fn start(inbox: &Arc<Inbox>) -> Option<RecommendedWatcher> {
    let own = Arc::clone(inbox);
    let config = Config::default()
        .with_event_kinds(EventKindMask::CORE)
        .with_follow_symlinks(false);
    let system = RecommendedWatcher::new(move |event| own.note(event), config);
    system
        .inspect_err(|error| tracing::warn!(%error, "folders are not watched"))
        .ok()
}

/// Makes the system watch these and nothing else.
fn register(system: &mut RecommendedWatcher, wanted: &[(PathBuf, bool)]) {
    let mut all: Vec<(PathBuf, RecursiveMode)> = Vec::new();
    for (folder, below) in wanted {
        if *below || !watches_each() {
            all.push((folder.clone(), RecursiveMode::Recursive));
        } else {
            all.push((folder.clone(), RecursiveMode::NonRecursive));
            all.extend(inside(folder).map(|path| (path, RecursiveMode::NonRecursive)));
        }
    }
    // Folders that are gone are not among them any more.
    let known = system.watched_paths().unwrap_or_default();
    let known: Vec<_> = known
        .into_iter()
        .map(|known| (known.path, known.recursive_mode))
        .collect();
    let is_known: HashSet<&(PathBuf, RecursiveMode)> = known.iter().collect();
    let is_wanted: HashSet<&(PathBuf, RecursiveMode)> = all.iter().collect();
    // One may be there in the other mode, so the old ones go first.
    for (path, _) in known.iter().filter(|known| !is_wanted.contains(known)) {
        if let Err(error) = system.unwatch(path) {
            tracing::debug!(%error, "was not watched");
        }
    }
    for (path, mode) in all.iter().filter(|wanted| !is_known.contains(wanted)) {
        if let Err(error) = system.watch(path, *mode) {
            tracing::debug!(%error, "is not watched");
        }
    }
}

fn inside(folder: &Path) -> impl Iterator<Item = PathBuf> {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let folders = entries.filter(|entry| {
        let is_hidden = entry.file_name().as_encoded_bytes().starts_with(b".");
        !is_hidden && entry.file_type().is_ok_and(|kind| kind.is_dir())
    });
    folders.map(|entry| entry.path()).take(INSIDE)
}

fn at(path: PathBuf) -> Location {
    Location {
        place: PlaceId::LOCAL,
        path: VPath::local(path),
        member: None,
    }
}

impl News {
    fn settle(self) -> Changes {
        let exists = |path: &Path| fs::symlink_metadata(path).is_ok();
        let mut renamed: Vec<(PathBuf, PathBuf)> = Vec::new();
        for (from, to) in self.renamed {
            // `a` to `b` to `c` is one rename.
            match renamed.iter_mut().rev().find(|(_, now)| *now == from) {
                Some((_, now)) => *now = to,
                None => renamed.push((from, to)),
            }
        }
        let (now, before): (Vec<_>, Vec<_>) = self.names.into_iter().partition(|name| exists(name));
        if let ([from], [to]) = (&unique(before)[..], &unique(now)[..]) {
            renamed.push((from.clone(), to.clone()));
        }
        // An editor saves by a rename to another name and back, and then both names count as new.
        renamed.retain(|(from, to)| from != to && !exists(from) && exists(to));
        Changes {
            folders: self.folders.into_iter().map(at).collect(),
            renamed: renamed
                .into_iter()
                .map(|(from, to)| (at(from), at(to)))
                .collect(),
        }
    }
}

fn unique(mut paths: Vec<PathBuf>) -> Vec<PathBuf> {
    paths.sort_unstable();
    paths.dedup();
    paths
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{Receiver, channel};

    use super::*;

    const LIMIT: Duration = Duration::from_secs(30);

    /// Everything that is told until `is_enough`.
    fn wait(told: &Receiver<Changes>, is_enough: impl Fn(&Changes) -> bool) -> Changes {
        let mut all = Changes::default();
        while !is_enough(&all) {
            let more = told.recv_timeout(LIMIT).expect("nothing more is told");
            all.folders.extend(more.folders);
            all.renamed.extend(more.renamed);
        }
        all
    }

    #[test]
    fn changes_are_told_with_their_folder() {
        let top = tempfile::tempdir().unwrap();
        // The temporary folder is behind a link on macOS.
        let top = fs::canonicalize(top.path()).unwrap();
        let top = top.join("top");
        let (inside, deep) = (top.join("inside"), top.join("inside/deep"));
        fs::create_dir_all(&deep).unwrap();
        fs::write(top.join("old.txt"), "1").unwrap();
        let (sender, told) = channel();
        let mut watcher = Watcher::new(move |changes| {
            let _ = sender.send(changes);
        });
        let watched = |below| {
            vec![Watched {
                folder: at(top.clone()),
                below,
            }]
        };
        let has = |folder: &Path| {
            let folder = at(folder.to_owned());
            move |changes: &Changes| changes.folders.contains(&folder)
        };
        watcher.watch(&watched(false), |_| false);
        // There is no answer when it has begun.
        let mut count = 0;
        while told.recv_timeout(Duration::from_millis(300)).is_err() {
            count += 1;
            assert!(count < 100, "nothing is told");
            fs::write(top.join("new.txt"), count.to_string()).unwrap();
        }
        fs::write(inside.join("cover.txt"), "1").unwrap();
        wait(&told, has(&inside));
        fs::rename(top.join("old.txt"), top.join("other.txt")).unwrap();
        let pair = (at(top.join("old.txt")), at(top.join("other.txt")));
        wait(&told, |changes| changes.renamed.contains(&pair));

        watcher.watch(&watched(true), |_| false);
        count = 0;
        loop {
            count += 1;
            assert!(count < 100, "nothing is told of the folders below");
            fs::write(deep.join("new.txt"), count.to_string()).unwrap();
            let more = told.recv_timeout(Duration::from_millis(300));
            if more.is_ok_and(|changes| has(&deep)(&changes)) {
                break;
            }
        }
        drop(watcher);
        // The thread has ended when nobody can tell any more.
        while told.recv_timeout(LIMIT).is_ok() {}
    }

    #[test]
    fn a_folder_on_a_usb_disk_is_not_held() {
        let above = tempfile::tempdir().unwrap();
        let folder = above.path().join("disk/photos");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("a.txt"), "1").unwrap();
        let (sender, told) = channel();
        let mut watcher = Watcher::new(move |changes| {
            let _ = sender.send(changes);
        });
        let watched = Watched {
            folder: at(folder.clone()),
            below: false,
        };
        watcher.watch(&[watched], |_| true);
        std::thread::sleep(Duration::from_millis(500));
        for name in ["b.txt", "c.txt"] {
            fs::write(folder.join(name), "1").unwrap();
            wait(&told, |changes| {
                changes.folders.contains(&at(folder.clone()))
            });
        }
        // Windows refuses this while any folder below is open. It can meet a look that runs.
        let other = above.path().join("other");
        let begun = Instant::now();
        while let Err(error) = fs::rename(above.path().join("disk"), &other) {
            assert!(begun.elapsed() < LIMIT, "{error}");
            std::thread::sleep(Duration::from_millis(50));
        }
        wait(&told, |changes| {
            changes.folders.contains(&at(folder.clone()))
        });
    }

    #[test]
    fn many_reports_are_told_together() {
        let folder = PathBuf::from("top");
        let mut state = State {
            watched: vec![(folder.clone(), false)],
            ..State::default()
        };
        let create = |path: PathBuf| Event {
            kind: EventKind::Create(CreateKind::File),
            paths: vec![path],
            attrs: Default::default(),
        };
        for n in 0..10_000 {
            assert!(state.note(Ok(create(folder.join(format!("{n}.jpg"))))));
        }
        assert!(state.note(Ok(create(folder.join("inside/a.jpg")))));
        assert!(!state.note(Ok(create(folder.join("inside/deep/a.jpg")))));
        assert!(!state.note(Ok(create("other/a.jpg".into()))));
        let folders = HashSet::from([folder.clone(), folder.join("inside")]);
        assert_eq!(state.news.folders, folders);
    }
}
