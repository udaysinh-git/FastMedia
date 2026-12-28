//! Folders that change while they are open.
//!
//! The watcher and the file operations say which folders are different, and their sets are listed
//! again. A listing keeps the slot of every file that is still there, so nothing moves without a
//! reason. New files get the next slots. While the user looks at one part of a folder or has chosen
//! something, everything from [`Held::base`] on stays out of the order until he asks for it.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use fm_core::{
    ItemDetails, ListState, Location, PlaceId, Row, SetId, SetSnapshot, StoreView, VPath, Version,
};
use fm_vfs::{ListSource, Watched};

use super::{Core, PicId};
use crate::Event;

/// Folders of files that were opened one by one.
const SCATTERED: usize = 32;

#[derive(Default)]
pub(super) struct State {
    on: bool,
    /// `on` and the sets as they were when `folders` was made, with whether they show the folders
    /// below.
    seen: (bool, Vec<(SetId, bool)>),
    /// As the watcher knows them.
    folders: Vec<Watched>,
    /// Has changed during a listing, which may have been past that place.
    pub again: HashSet<SetId>,
    held: HashMap<SetId, Held>,
}

/// New files of one set.
#[derive(Default)]
struct Held {
    hold: bool,
    /// The files from this slot on came after the first listing. `None` before its end.
    base: Option<u32>,
    waiting: u32,
    /// Made by the user in this program.
    own: HashSet<Location>,
}

fn is_whole(set: &SetSnapshot) -> bool {
    matches!(set.state, ListState::Complete)
}

impl Core {
    pub(super) fn set_watching(&mut self, on: bool) {
        self.watch.on = on;
    }

    /// The local folders of all open sets, when they are other ones than before.
    pub(super) fn folders_to_watch(&mut self) -> Option<Vec<Watched>> {
        let sets = self.sets.iter();
        let mut seen: Vec<_> = sets.map(|(id, set)| (*id, set.view.subfolders)).collect();
        seen.sort_unstable_by_key(|(id, _)| id.0);
        let seen = (self.watch.on, seen);
        let state = &mut self.watch;
        if seen == state.seen {
            return None;
        }
        state.held.retain(|id, _| self.sets.contains_key(id));
        state.again.retain(|id| self.sets.contains_key(id));
        state.seen = seen;
        let mut folders: Vec<Watched> = Vec::new();
        let mut add = |folder: Location, below: bool| {
            if folder.place != PlaceId::LOCAL {
                return;
            }
            match folders.iter_mut().find(|known| known.folder == folder) {
                Some(known) => known.below |= below,
                None => folders.push(Watched { folder, below }),
            }
        };
        for set in self.sets.values().filter(|_| state.on) {
            match &set.source {
                ListSource::Folder(folder) => add(folder.clone(), set.view.subfolders),
                ListSource::Files(files) => {
                    let parents: HashSet<&Path> = files.iter().filter_map(parent).collect();
                    for folder in parents.into_iter().take(SCATTERED) {
                        add(local(folder.to_owned()), false);
                    }
                }
            }
        }
        let bytes = |watched: &Watched| watched.folder.path.as_bytes().to_vec();
        folders.sort_by_cached_key(bytes);
        if folders == state.folders {
            return None;
        }
        state.folders.clone_from(&folders);
        Some(folders)
    }

    /// Lists the sets of these folders again. A file operation calls it too when it ends.
    pub(super) fn folders_changed(&mut self, changed: &[Location]) {
        let paths: HashSet<&Path> = changed.iter().filter_map(|at| at.path.as_local()).collect();
        let shows = |source: &ListSource, below: bool| match source {
            ListSource::Folder(folder) => {
                let is_right_inside = |path: &&Path| path.parent() == folder.path.as_local();
                changed.contains(folder)
                    // The date of a folder inside is another one.
                    || folder.place == PlaceId::LOCAL
                        && (paths.iter().any(is_right_inside)
                            || below && paths.iter().any(|path| is_below(path, folder)))
            }
            ListSource::Files(files) => files
                .iter()
                .any(|file| parent(file).is_some_and(|folder| paths.contains(folder))),
        };
        let sets = self.sets.iter();
        let sets = sets.filter(|(_, set)| shows(&set.source, set.view.subfolders));
        let sets: Vec<(SetId, bool)> = sets.map(|(id, set)| (*id, set.is_listing())).collect();
        for (set, is_listing) in sets {
            if is_listing {
                // Starting over each time would never come to an end while files are copied.
                self.watch.again.insert(set);
            } else {
                self.list(set);
            }
        }
        self.folder_thumbs_changed(changed);
        self.index_again(changed);
    }

    /// At the end of a listing.
    pub(super) fn list_once_more(&mut self, id: SetId) {
        let is_idle = self.sets.get(&id).is_some_and(super::sets::Set::is_idle);
        if is_idle && self.watch.again.remove(&id) {
            self.list(id);
        }
    }

    /// The files keep their slots, so they stay chosen and in focus. Their folder is listed next.
    pub(super) fn renamed(&mut self, files: Vec<(Location, Location)>) {
        if files.is_empty() {
            return;
        }
        let new_names: HashMap<Location, Location> = files.into_iter().collect();
        let olds: HashSet<String> = new_names.keys().map(name_of).collect();
        let news: HashSet<&Location> = new_names.values().collect();
        let new_display: HashSet<String> = new_names.values().map(name_of).collect();
        let mut moved = Vec::new();
        let mut restart = Vec::new();
        for (id, set) in &mut self.sets {
            let store = &set.snapshot.store;
            let mut names = HashMap::new();
            let mut taken = HashSet::new();
            for slot in 0..set.snapshot.rank.len() as u32 {
                let Some(row) = store.row(slot) else { continue };
                let may_be_old = olds.contains(row.name);
                if row.flags.contains(fm_core::EntryFlags::DELETED)
                    || !may_be_old && !new_display.contains(row.name)
                {
                    continue;
                }
                let Some(location) = store.location(slot) else {
                    continue;
                };
                if news.contains(&location) {
                    taken.insert(location.clone());
                }
                if let Some(new) = new_names.get(&location)
                    && stays(&set.source, set.view.subfolders, new)
                {
                    names.insert(slot, (name_of(new), location, new.clone()));
                }
            }
            // It has replaced a file that is known, and that one keeps its slot.
            names.retain(|_, (_, _, new)| !taken.contains(new));
            if names.is_empty() {
                continue;
            }
            let own = names.values();
            moved.extend(own.map(|(_, old, new)| (old.clone(), new.clone())));
            let names = names.into_iter();
            let names = names.map(|(slot, (name, _, new))| (slot, (name, new)));
            let store = Renamed {
                inner: Arc::clone(store),
                names: names.collect(),
            };
            Arc::make_mut(&mut set.snapshot).store = Arc::new(store);
            if set.is_listing() {
                restart.push(*id);
            }
        }
        for (old, new) in moved {
            self.move_pictures(&old, &new);
        }
        // They look for the old names.
        for set in restart {
            self.list(set);
        }
    }

    fn move_pictures(&mut self, old: &Location, new: &Location) {
        let pages = self.pics.iter().filter(|(_, pic)| pic.location == *old);
        let pages: Vec<(PicId, u32)> = pages.map(|(id, pic)| (*id, pic.page)).collect();
        for (id, page) in pages {
            if let Some(picture) = self.pics.get_mut(&id) {
                picture.location = new.clone();
            }
            self.places.remove(&(old.clone(), page));
            self.places.insert((new.clone(), page), id);
        }
    }

    /// The user expects to see these at once.
    pub(super) fn own_files(&mut self, files: &[Location]) {
        for held in self.watch.held.values_mut() {
            held.own.extend(files.iter().cloned());
        }
    }

    /// Whether new files of a set wait for [`Core::accept_pending`].
    pub(super) fn hold_additions(&mut self, id: SetId, hold: bool) {
        if !self.sets.contains_key(&id) {
            return;
        }
        let held = self.watch.held.entry(id).or_default();
        held.hold = hold;
        if !hold && held.waiting > 0 {
            self.accept_pending(id);
        }
    }

    pub(super) fn accept_pending(&mut self, id: SetId) {
        let Some(set) = self.sets.get(&id) else {
            return;
        };
        if set.is_listing() {
            self.hold_nothing(id);
        } else if set.is_idle() {
            self.arrange(id);
        }
        // Else it is being arranged, which shows everything.
    }

    /// The next listing shows all that it finds.
    pub(super) fn hold_nothing(&mut self, id: SetId) {
        if let Some(held) = self.watch.held.get_mut(&id) {
            held.base = None;
            held.own.clear();
        }
    }

    /// A new order of the whole set, so everything has moved anyway.
    pub(super) fn all_shown(&mut self, id: SetId, new: &SetSnapshot) {
        let Some(held) = self.watch.held.get_mut(&id) else {
            return;
        };
        held.own.clear();
        held.base = held.base.map(|_| new.rank.len() as u32);
        self.tell_waiting(id, 0);
    }

    fn tell_waiting(&mut self, id: SetId, count: u32) {
        if let Some(held) = self.watch.held.get_mut(&id)
            && std::mem::replace(&mut held.waiting, count) != count
        {
            let event = Event::PendingAdditions { set: id, count };
            self.out.changes.push(event);
        }
    }

    /// Every new listing of a set goes through here before anybody sees it. `None` keeps it back,
    /// and what is given out can leave the additions out.
    pub(super) fn hold_back(&mut self, id: SetId, new: SetSnapshot) -> Option<SetSnapshot> {
        let held = self.watch.held.entry(id).or_default();
        let len = new.rank.len() as u32;
        let Some(base) = held.base.filter(|_| held.hold) else {
            if is_whole(&new) || held.base.is_some() {
                held.base = Some(len);
                held.own.clear();
            }
            self.tell_waiting(id, 0);
            return Some(new);
        };
        let waits = |slot: u32| {
            let is_own = || {
                let location = new.store.location(slot);
                location.is_some_and(|location| held.own.contains(&location))
            };
            slot >= base && (held.own.is_empty() || !is_own())
        };
        let order: Arc<[u32]> = if len > base {
            let shown = new.order.iter().copied();
            shown.filter(|slot| !waits(*slot)).collect()
        } else {
            Arc::clone(&new.order)
        };
        let count = (new.order.len() - order.len()) as u32;
        self.tell_waiting(id, count);
        if count == 0 {
            return Some(new);
        }
        let mut rank = vec![u32::MAX; new.rank.len()];
        for (at, slot) in order.iter().enumerate() {
            rank[*slot as usize] = at as u32;
        }
        Some(SetSnapshot {
            order,
            rank: rank.into(),
            ..new
        })
    }
}

fn local(path: PathBuf) -> Location {
    Location {
        place: PlaceId::LOCAL,
        path: VPath::local(path),
        member: None,
    }
}

fn parent(file: &Location) -> Option<&Path> {
    file.path.as_local()?.parent()
}

fn is_below(path: &Path, folder: &Location) -> bool {
    let folder = folder.path.as_local();
    folder.is_some_and(|folder| path.starts_with(folder))
}

fn name_of(file: &Location) -> String {
    let name = file.path.as_local().and_then(Path::file_name);
    name.unwrap_or_default().to_string_lossy().into_owned()
}

/// Whether a set still has the file after it has got this name.
fn stays(source: &ListSource, below: bool, file: &Location) -> bool {
    match source {
        ListSource::Folder(folder) => {
            parent(file).is_some()
                && (parent(file) == folder.path.as_local()
                    || below && parent(file).is_some_and(|parent| is_below(parent, folder)))
        }
        ListSource::Files(_) => true,
    }
}

/// A store in which some files have another name. The next listing takes the names over.
struct Renamed {
    inner: Arc<dyn StoreView>,
    names: HashMap<u32, (String, Location)>,
}

impl StoreView for Renamed {
    fn row(&self, slot: u32) -> Option<Row<'_>> {
        let row = self.inner.row(slot)?;
        Some(match self.names.get(&slot) {
            Some((name, _)) => Row { name, ..row },
            None => row,
        })
    }

    fn location(&self, slot: u32) -> Option<Location> {
        match self.names.get(&slot) {
            Some((_, location)) => Some(location.clone()),
            None => self.inner.location(slot),
        }
    }

    fn version(&self, slot: u32) -> Option<Version> {
        self.inner.version(slot)
    }

    fn details(&self, slot: u32) -> Option<Arc<ItemDetails>> {
        self.inner.details(slot)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::Arc;
    use std::sync::mpsc::{Receiver, channel};
    use std::time::Duration;

    use fm_config::FolderThumbs;
    use fm_core::{
        DemandMode, GridSource as _, ItemId, Size, SurfaceKey, ThumbBucket, ViewId, VisibleRange,
    };
    use fm_testkit::corpus_bytes;
    use fm_testkit::uploader::HeadlessUploader;
    use fm_vfs::FolderView;

    use super::super::{Output, Run};
    use super::*;
    use crate::core::Input;
    use crate::fake::Files;
    use crate::{Command, Engine, EngineConfig, OpId, ThumbState};

    fn open_command(at: &Location) -> Command {
        Command::OpenFolder {
            at: at.clone(),
            view: FolderView::default(),
            first: None,
        }
    }

    struct Bench {
        core: Core,
        at: Location,
        run: Run,
    }

    impl Bench {
        /// An open folder with these files, listed to the end.
        fn new(names: &[&str]) -> Self {
            let outside = Arc::new(crate::job::RealOutside(Arc::default()));
            let mut core = Core::new(fm_core::Size::new(9, 9), None, 1, outside);
            let at = local("folder".into());
            let inputs = [Input::Command(OpId(1), open_command(&at))];
            let run = core.step(Duration::ZERO, inputs).lists.remove(0).0;
            let mut bench = Self { core, at, run };
            bench.listed(names);
            bench
        }

        fn step(&mut self, input: Input) -> Output {
            let out = self.core.step(Duration::ZERO, [input]);
            if let Some((run, ..)) = out.lists.last() {
                self.run = *run;
            }
            out
        }

        fn listed(&mut self, names: &[&str]) -> Output {
            let names: Vec<String> = names.iter().map(|name| (*name).to_owned()).collect();
            let rev = 1 + self.core.sets[&self.run.set].snapshot.rev;
            let set = Files::of(0, &names).snapshot(self.run.set, rev, ListState::Complete);
            self.step(Input::Listed(self.run, set));
            self.step(Input::ListEnded(self.run, Ok(())))
        }

        fn command(&mut self, command: Command) -> Output {
            self.step(Input::Command(OpId(2), command))
        }

        fn shown(&self) -> Vec<u32> {
            self.core.sets[&self.run.set].snapshot.order.to_vec()
        }
    }

    #[test]
    fn folders_are_told_once() {
        let mut bench = Bench::new(&["a.jpg"]);
        assert_eq!(bench.core.folders_to_watch(), None);
        let watched = bench.command(Command::Watch(true)).watch;
        let folder = bench.at.clone();
        let below = false;
        assert_eq!(watched, Some(vec![Watched { folder, below }]));
        let at = bench.at.clone();
        let out = bench.step(Input::FoldersChanged(vec![at.clone()]));
        assert_eq!((out.watch, out.lists.len()), (None, 1));
        // The listing that runs may have been past the change, so another one follows.
        let out = bench.step(Input::FoldersChanged(vec![at]));
        assert!(out.lists.is_empty());
        assert_eq!(bench.listed(&["a.jpg"]).lists.len(), 1);
        assert!(bench.listed(&["a.jpg"]).lists.is_empty());
        let other = Input::FoldersChanged(vec![local("other".into())]);
        assert!(bench.step(other).lists.is_empty());
        let watched = bench.command(Command::Watch(false)).watch;
        assert_eq!(watched, Some(Vec::new()));
    }

    #[test]
    fn new_files_wait_until_the_user_asks_for_them() {
        let mut bench = Bench::new(&["a.jpg", "b.jpg"]);
        let set = bench.run.set;
        bench.command(Command::HoldAdditions { set, hold: true });
        let changed = Input::FoldersChanged(vec![bench.at.clone()]);
        bench.step(changed);
        bench.listed(&["a.jpg", "b.jpg", "c.jpg", "d.jpg"]);
        assert_eq!(bench.shown(), [0, 1]);
        assert_eq!(bench.core.watch.held[&set].waiting, 2);
        // What the user has made himself comes at once.
        bench.step(Input::OwnFiles(vec![local("folder/d.jpg".into())]));
        let changed = Input::FoldersChanged(vec![bench.at.clone()]);
        bench.step(changed);
        bench.listed(&["a.jpg", "b.jpg", "c.jpg", "d.jpg"]);
        assert_eq!(bench.shown(), [0, 1, 3]);
        assert_eq!(bench.core.watch.held[&set].waiting, 1);

        let out = bench.command(Command::AcceptPending { set });
        let (run, snapshot, view) = &out.arrange[0];
        let all = fm_vfs::arrange(snapshot, view);
        bench.step(Input::Arranged(*run, all));
        assert_eq!(bench.shown(), [0, 1, 2, 3]);
        assert_eq!(bench.core.watch.held[&set].waiting, 0);
    }

    #[test]
    fn a_renamed_file_keeps_its_slot() {
        let mut bench = Bench::new(&["a.jpg", "b.jpg"]);
        let file = |name: &str| local(format!("folder/{name}").into());
        // `b.jpg` is there already and keeps its own.
        let taken = vec![(file("a.jpg"), file("b.jpg"))];
        bench.step(Input::Renamed(taken));
        let store = |bench: &Bench| Arc::clone(&bench.core.sets[&bench.run.set].snapshot.store);
        assert_eq!(store(&bench).location(0), Some(file("a.jpg")));
        let away = vec![(file("b.jpg"), local("other/b.jpg".into()))];
        bench.step(Input::Renamed(away));
        assert_eq!(store(&bench).location(1), Some(file("b.jpg")));
        bench.step(Input::Renamed(vec![(file("a.jpg"), file("c.jpg"))]));
        assert_eq!(store(&bench).row(0).map(|row| row.name), Some("c.jpg"));
        assert_eq!(store(&bench).location(0), Some(file("c.jpg")));
    }

    struct Desk {
        engine: Engine,
        woken: Receiver<()>,
        set: SetId,
    }

    impl Desk {
        fn open(folder: &Path) -> Self {
            let (wake, woken) = channel();
            let config = EngineConfig {
                canvas: Size::new(120, 160),
                cache_bytes: Some(64 << 20),
            };
            let wake = Arc::new(move || {
                // The test may have ended.
                let _ = wake.send(());
            });
            let engine = Engine::start(config, wake);
            engine.send(Command::Watch(true));
            engine.send(open_command(&local(folder.to_owned())));
            let mut desk = Self {
                engine,
                woken,
                set: SetId(0),
            };
            let mut events = Vec::new();
            while desk.set == SetId(0) {
                let woken = desk.woken.recv_timeout(Duration::from_secs(60));
                woken.expect("the engine says no more");
                desk.engine.drain(&mut events);
                for event in &events {
                    if let Event::SetOpened { set, .. } = event {
                        desk.set = *set;
                    }
                }
            }
            desk
        }

        fn wait(&self, until: impl Fn(&Engine, &SetSnapshot) -> bool) {
            let mut events = Vec::new();
            loop {
                let set = self.engine.snapshot(self.set).unwrap();
                if until(&self.engine, &set) {
                    return;
                }
                let woken = self.woken.recv_timeout(Duration::from_secs(60));
                if woken.is_err() {
                    panic!("the engine says no more, and shows {:?}", names(&set));
                }
                self.engine.drain(&mut events);
            }
        }
    }

    fn names(set: &SetSnapshot) -> Vec<String> {
        let rows = (0..set.len()).filter_map(|at| set.row(set.item_at(at)?));
        rows.map(|row| row.name.to_owned()).collect()
    }

    /// Always the same ones.
    fn random(state: &mut u64) -> usize {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        (*state >> 8) as usize
    }

    #[test]
    fn random_changes_end_like_a_new_listing() {
        let folder = tempfile::tempdir().unwrap();
        let folder = fs::canonicalize(folder.path()).unwrap();
        let mut files: Vec<String> = (0..50).map(|n| format!("{n}.txt")).collect();
        for name in &files {
            fs::write(folder.join(name), "1").unwrap();
        }
        let desk = Desk::open(&folder);
        // A listing that is complete says nothing about the watcher, so this waits for a change.
        fs::write(folder.join("first.txt"), "1").unwrap();
        let mut seed = 0x2545_f491_4f6c_dd1d;
        for step in 0..200 {
            let name = format!("new {step}.txt");
            match random(&mut seed) % 3 {
                0 => {
                    fs::write(folder.join(&name), "1").unwrap();
                    files.push(name);
                }
                1 if !files.is_empty() => {
                    let old = files.swap_remove(random(&mut seed) % files.len());
                    fs::remove_file(folder.join(old)).unwrap();
                }
                _ if !files.is_empty() => {
                    let at = random(&mut seed) % files.len();
                    let old = std::mem::replace(&mut files[at], name);
                    fs::rename(folder.join(old), folder.join(&files[at])).unwrap();
                }
                _ => {}
            }
            if step % 20 == 0 {
                std::thread::sleep(Duration::from_millis(130));
            }
        }
        files.push("first.txt".into());
        files.sort();
        desk.wait(|_, set| {
            let mut shown = names(set);
            shown.sort();
            shown == files
        });
        let item = |set: &SetSnapshot, name: &str| {
            let items = (0..set.len()).filter_map(|at| set.item_at(at));
            let mut items = items.filter(|item| set.row(*item).is_some_and(|row| row.name == name));
            items.next()
        };
        // A listing for the changes before may still run. It would find the new name before the
        // rename is reported, and then the file counts as a new one.
        std::thread::sleep(Duration::from_secs(2));
        let before = item(&desk.engine.snapshot(desk.set).unwrap(), "first.txt");
        fs::rename(folder.join("first.txt"), folder.join("last.txt")).unwrap();
        desk.wait(|_, set| item(set, "last.txt").is_some());
        let set = desk.engine.snapshot(desk.set).unwrap();
        assert_eq!(item(&set, "last.txt"), before, "it is still the same item");
        desk.engine.shutdown(Duration::from_secs(60));
    }

    #[test]
    fn the_tile_of_a_folder_follows_a_file_inside() {
        let folder = tempfile::tempdir().unwrap();
        let folder = fs::canonicalize(folder.path()).unwrap();
        let cover = folder.join("album").join("cover.jpg");
        fs::create_dir(folder.join("album")).unwrap();
        fs::write(&cover, corpus_bytes("a.jpg")).unwrap();
        let desk = Desk::open(&folder);
        desk.engine.set_folder_thumbs(FolderThumbs::Cover, false);
        let gpu = HeadlessUploader::new(4096, 1 << 30);
        desk.engine.gpu_ready(Arc::new(gpu));
        let bucket = ThumbBucket::Px320;
        let item = ItemId {
            set: desk.set,
            slot: 0,
        };
        let look = || {
            let demand = fm_core::Demand {
                rev: 1,
                mode: DemandMode::Browser,
                focus: Default::default(),
                canvas: Size::new(120, 160),
                nav: Default::default(),
                visible: [VisibleRange {
                    set: desk.set,
                    set_rev: 1,
                    items: 0..1,
                    bucket,
                }]
                .into_iter()
                .collect(),
                media_playing: false,
            };
            desk.engine.set_demand(ViewId(1), demand);
        };
        let key = |engine: &Engine| -> Option<SurfaceKey> {
            match engine.thumb(item, bucket) {
                ThumbState::Ready(key) => Some(key),
                _ => None,
            }
        };
        look();
        desk.wait(|engine, _| key(engine).is_some());
        let before = key(&desk.engine);
        // The date of the folder stays, since no name in it is new.
        fs::write(&cover, corpus_bytes("b.jpg")).unwrap();
        desk.wait(|engine, _| key(engine) != before);
        assert!(key(&desk.engine).is_some(), "the old one stays until then");
        desk.engine.shutdown(Duration::from_secs(60));
    }
}
