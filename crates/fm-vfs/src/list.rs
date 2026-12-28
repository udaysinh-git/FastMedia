use std::collections::{HashMap, VecDeque};
use std::ops::Range;
use std::path::Path;
use std::sync::mpsc::{Sender, channel, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use fm_core::{
    ByteSource, Cancel, EntryFlags, FormatId, ListState, Location, MediaKind, PlaceId, Row, SetId,
    SetSnapshot, Sort, SortKey, StoreView, VPath, VfsError, VfsErrorKind,
};

use crate::local::LocalStorage;
use crate::natural::{Keys, fold};
use crate::sort::{Kinds, Order, order};
use crate::storage::{
    Caps, Entry, ListOpts, ListPage, Name, Stat, Storage, is_below, is_plain, join, split,
};
use crate::store::Builder;

/// Reads the entries of a set. The engine runs it on a listing thread of the volume, and tests put
/// a fake in its place.
pub trait Lister: Send + Sync {
    /// Blocks until the listing is complete, has failed or `cancel` fires.
    ///
    /// `publish` gets a snapshot after each batch: the first after 256 entries or 10 ms, then in
    /// growing steps. Each has a higher `rev` and keeps the slots of the one before. A batch that
    /// brings nothing new is left out, so listing an unchanged folder again gives one snapshot,
    /// with the old store.
    ///
    /// `ListState::Complete` says that all names are there. Where sizes and dates cost a request
    /// each, more snapshots with `Complete` follow and bring them, unless the order needs them
    /// from the start. The last snapshot has everything.
    ///
    /// An error after the first entries is published as `ListState::Partial` and is not returned.
    /// After `cancel` the result is the error `Cancelled`.
    fn list(
        &self,
        request: &ListRequest,
        cancel: &Cancel,
        publish: &mut dyn FnMut(SetSnapshot),
    ) -> Result<(), VfsError>;
}

#[derive(Clone, Debug)]
pub struct ListRequest {
    pub set: SetId,
    pub source: ListSource,
    pub view: FolderView,
    /// What is already on screen, from [`known_files`] or an older listing. Its items keep their
    /// slots, and new revisions count on from it.
    pub known: Option<SetSnapshot>,
    /// What is on screen. Where sizes and dates cost a request each, these come first.
    pub visible: OnScreen,
}

/// Positions in the order of the last snapshot that are on screen. All clones are one, so it can
/// move while a listing goes on.
#[derive(Clone, Debug, Default)]
pub struct OnScreen(Arc<Mutex<Range<usize>>>);

impl OnScreen {
    pub fn set(&self, items: Range<usize>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = items;
    }

    fn get(&self) -> Range<usize> {
        let items = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        items.clone()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ListSource {
    Folder(Location),
    /// Several files opened together. The set holds these and nothing else, in this order until
    /// the user picks another one than the default.
    Files(Vec<Location>),
}

/// What of a folder is shown, and in which order. Files from [`known_files`] were opened by name,
/// so `hidden` and `media_only` do not hide them.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct FolderView {
    pub sort: Sort,
    /// Part of a name, compared without case. Empty shows everything.
    pub filter: String,
    /// Shows only these kinds of files, and folders.
    pub kinds: Kinds,
    /// List the folders below as well. A change needs a new listing, [`arrange`] ignores it.
    pub subfolders: bool,
    pub hidden: bool,
    /// Leave out folders and files that no viewer opens. Set for a file opened from the system.
    pub media_only: bool,
}

/// Lists local folders.
#[derive(Clone, Copy, Debug, Default)]
pub struct LocalLister;

impl Lister for LocalLister {
    fn list(
        &self,
        request: &ListRequest,
        cancel: &Cancel,
        publish: &mut dyn FnMut(SetSnapshot),
    ) -> Result<(), VfsError> {
        list_storage(&LocalStorage, request, cancel, publish)
    }
}

/// [`Lister::list`] for any place.
pub fn list_storage(
    storage: &dyn Storage,
    request: &ListRequest,
    cancel: &Cancel,
    publish: &mut dyn FnMut(SetSnapshot),
) -> Result<(), VfsError> {
    let mut known = request.known.clone();
    if let ListSource::Files(files) = &request.source
        && known.as_ref().is_none_or(|known| known.rank.is_empty())
    {
        known = Some(known_files(request.set, files));
    }
    if let ListSource::Folder(folder) = &request.source
        && known.as_ref().is_none_or(|known| known.rank.is_empty())
        && storage.known_list(&folder.path).is_some()
    {
        // The last snapshot is what the answer of the server is compared with.
        let mut keep = |snapshot: SetSnapshot| {
            let found = snapshot.order.len() as u32;
            let snapshot = SetSnapshot {
                state: ListState::Listing { found },
                ..snapshot
            };
            known = Some(snapshot.clone());
            publish(snapshot);
        };
        let kept = Kept(storage);
        Listing::new(&kept, request, None, cancel, &mut keep)?.folder(folder)?;
    }
    let mut listing = Listing::new(storage, request, known, cancel, publish)?;
    match &request.source {
        ListSource::Folder(folder) => listing.folder(folder),
        ListSource::Files(_) => listing.files(),
    }
}

/// The folders of a place as they were the last time.
struct Kept<'a>(&'a dyn Storage);

impl Storage for Kept<'_> {
    fn place(&self) -> PlaceId {
        self.0.place()
    }

    fn caps(&self) -> Caps {
        Caps {
            stats_in_list: true,
            ..self.0.caps()
        }
    }

    fn list(
        &self,
        folder: &VPath,
        _: ListOpts,
        _: &Cancel,
        page: &mut dyn FnMut(ListPage) -> Result<(), VfsError>,
    ) -> Result<(), VfsError> {
        let entries = self.0.known_list(folder).unwrap_or_default();
        page(ListPage { entries })
    }

    fn stat(&self, _: &VPath, _: &Cancel) -> Result<Stat, VfsError> {
        Err(VfsErrorKind::Unsupported.into())
    }

    fn open(&self, _: &VPath, _: u64, _: &Cancel) -> Result<Arc<dyn ByteSource>, VfsError> {
        Err(VfsErrorKind::Unsupported.into())
    }
}

/// A set of files whose names are known, without any disk access. The file at index `n` gets slot
/// `n`. The engine uses it to show a picture before the listing of its folder has begun.
pub fn known_files(set: SetId, files: &[Location]) -> SetSnapshot {
    let place = files.first().map(|file| file.place).unwrap_or_default();
    let mut builder = Builder::new(place);
    for file in files {
        let path = match &file.member {
            Some(member) => &*member.0,
            None => file.path.as_bytes(),
        };
        let start = path
            .iter()
            .rposition(|b| *b == b'/' || cfg!(windows) && *b == b'\\');
        let name = String::from_utf8_lossy(&path[start.map_or(0, |at| at + 1)..]);
        let row = Row {
            name: &name,
            // Opened on purpose, so `ts` is a film until the listing has looked inside.
            kind: FormatId::from_name(&name).map_or(MediaKind::Other, FormatId::kind),
            size: None,
            mtime_ns: None,
            flags: EntryFlags::OPENED,
        };
        if builder.adopt(Some(file), Some(row), None).is_err() {
            break;
        }
    }
    let slots: Arc<[u32]> = (0..builder.len() as u32).collect();
    SetSnapshot {
        id: set,
        rev: 1,
        state: ListState::Listing {
            found: slots.len() as u32,
        },
        store: builder.store,
        order: Arc::clone(&slots),
        rank: slots,
    }
}

/// The same entries in another order or with another filter, with the next `rev`. Can take tens of
/// milliseconds for a large folder, so it does not belong on the interface thread.
pub fn arrange(snapshot: &SetSnapshot, view: &FolderView) -> SetSnapshot {
    let mut keys = Keys::default();
    for slot in 0..snapshot.rank.len() as u32 {
        keys.push(snapshot.store.row(slot).map_or("", |row| row.name));
    }
    let Order { order, rank } = order(&*snapshot.store, &keys, view);
    SetSnapshot {
        rev: snapshot.rev + 1,
        order,
        rank,
        ..snapshot.clone()
    }
}

/// Entries after which a listing is published. Growing steps keep the work for sorting linear.
const STEPS: [usize; 5] = [256, 1_000, 4_000, 16_000, 64_000];
const LAST_STEP: usize = 100_000;
const FIRST_BATCH: Duration = Duration::from_millis(10);
/// Between two snapshots that only bring sizes and dates.
const STATS_EVERY: Duration = Duration::from_secs(1);
/// So many folders below are read at the same time, since a server takes its time for each.
const FOLDERS: usize = 4;
/// Files that came while others went, up to which a listing asks for the size and date of each.
const RENAMES: usize = 64;
/// Pages that may wait for the listing.
const PAGES: usize = 16;

fn next_step(len: usize) -> usize {
    let step = STEPS.into_iter().find(|step| *step > len);
    step.unwrap_or((len / LAST_STEP + 1) * LAST_STEP)
}

/// Slots by name in one folder, as they were before this listing.
#[derive(Default)]
struct Known {
    names: HashMap<Name, u32>,
    /// In lower case, for places that ignore the case.
    folded: HashMap<String, u32>,
}

struct Listing<'a> {
    storage: &'a dyn Storage,
    request: &'a ListRequest,
    cancel: &'a Cancel,
    publish: &'a mut dyn FnMut(SetSnapshot),
    builder: Builder,
    known: HashMap<u32, Known>,
    known_store: Option<Arc<dyn StoreView>>,
    /// By slot, for the slots that were there before.
    seen: Vec<bool>,
    /// Entries whose name differs from a known one only in case. They are the same file, unless
    /// the exact name turns up too.
    respelled: Vec<(u32, u32, Entry)>,
    /// Slots of files that are gone since the last listing.
    missing: Vec<u32>,
    found: usize,
    /// The store is not the known one any more.
    changed: bool,
    rev: u64,
    /// As published last.
    order: Order,
    /// Number of slots that is worth the next snapshot. `None` before the first.
    next: Option<usize>,
    begun: Instant,
}

impl<'a> Listing<'a> {
    fn new(
        storage: &'a dyn Storage,
        request: &'a ListRequest,
        known: Option<SetSnapshot>,
        cancel: &'a Cancel,
        publish: &'a mut dyn FnMut(SetSnapshot),
    ) -> Result<Self, VfsError> {
        let mut listing = Self {
            storage,
            request,
            cancel,
            publish,
            builder: Builder::new(storage.place()),
            known: HashMap::new(),
            known_store: None,
            seen: Vec::new(),
            respelled: Vec::new(),
            missing: Vec::new(),
            found: 0,
            changed: false,
            rev: 0,
            order: Order::default(),
            next: None,
            begun: Instant::now(),
        };
        if let Some(known) = known {
            listing.adopt(known)?;
        }
        Ok(listing)
    }

    fn adopt(&mut self, snapshot: SetSnapshot) -> Result<(), VfsError> {
        let store = snapshot.store;
        for slot in 0..snapshot.rank.len() as u32 {
            let row = store.row(slot);
            let gone = row.is_none_or(|row| row.flags.contains(EntryFlags::DELETED));
            let location = store.location(slot);
            let details = store.details(slot);
            let parts = self.builder.adopt(location.as_ref(), row, details)?;
            // A file that comes back gets a new slot.
            self.seen.push(gone);
            if let Some((folder, name)) = parts.filter(|_| !gone) {
                let known = self.known.entry(folder).or_default();
                if self.storage.caps().ignores_case {
                    known.folded.insert(fold(&name.display()), slot);
                }
                known.names.insert(name, slot);
            }
        }
        self.known_store = Some(store);
        self.rev = snapshot.rev;
        self.order = Order {
            order: snapshot.order,
            rank: snapshot.rank,
        };
        Ok(())
    }

    fn check(&self) -> Result<(), VfsError> {
        if self.cancel.is_cancelled() {
            Err(VfsErrorKind::Cancelled.into())
        } else {
            Ok(())
        }
    }

    fn folder(&mut self, root: &Location) -> Result<(), VfsError> {
        let (storage, cancel) = (self.storage, self.cancel);
        if !is_plain(root, storage.place()) {
            return Err(VfsErrorKind::Unsupported.into());
        }
        let opts = ListOpts {
            stats: matches!(
                self.request.view.sort.key,
                SortKey::Modified | SortKey::Size
            ),
        };
        let mut queue = VecDeque::new();
        let page = &mut |page| self.page(&root.path, page, &mut queue);
        let result = storage.list(&root.path, opts, cancel, page);
        self.check()?;
        let below = match result {
            Err(error) if self.found == 0 => return Err(error),
            Ok(()) if !queue.is_empty() => self.below(queue, opts),
            Ok(()) => Ok(Vec::new()),
            Err(error) => Err(error),
        };
        self.check()?;
        let unread = match below {
            Ok(unread) => unread,
            Err(error) => {
                self.settle_spelling()?;
                self.publish(ListState::Partial(Arc::new(error)), true);
                return Ok(());
            }
        };
        self.settle_spelling()?;
        self.remove_missing(&unread)?;
        self.join_renamed()?;
        self.publish(ListState::Complete, true);
        if storage.caps().stats_in_list || opts.stats {
            return Ok(());
        }
        if self.read_stats(ListState::Complete)? {
            self.publish(ListState::Complete, true);
        }
        Ok(())
    }

    /// Reads the folders in `queue` and all below them. Returns those that could not be read.
    fn below(
        &mut self,
        mut queue: VecDeque<VPath>,
        opts: ListOpts,
    ) -> Result<Vec<VPath>, VfsError> {
        let storage = self.storage;
        thread::scope(|scope| {
            // Also ends the other folders when this returns early.
            let stop = StopAtEnd(self.cancel.child());
            let (answer, answers) = sync_channel(PAGES);
            let mut idle: Vec<Sender<VPath>> = Vec::new();
            for reader in 0..FOLDERS {
                let (sender, folders) = channel::<VPath>();
                let (answer, cancel) = (answer.clone(), stop.0.clone());
                thread::Builder::new()
                    .name("folders".into())
                    .spawn_scoped(scope, move || {
                        for path in folders {
                            let page = &mut |page| {
                                let page = Answer::Page(path.clone(), page);
                                let sent = answer.send(page);
                                sent.map_err(|_| VfsErrorKind::Cancelled.into())
                            };
                            let result = storage.list(&path, opts, &cancel, page);
                            if answer.send(Answer::End(reader, path, result)).is_err() {
                                return;
                            }
                        }
                    })?;
                idle.push(sender);
            }
            drop(answer);
            let readers = idle.clone();
            let mut unread = Vec::new();
            loop {
                while !idle.is_empty()
                    && let Some(path) = queue.pop_front()
                    && let Some(reader) = idle.pop()
                {
                    // A reader ends only with this function.
                    let _ = reader.send(path);
                }
                if idle.len() == FOLDERS {
                    return Ok(unread);
                }
                match answers.recv() {
                    Ok(Answer::Page(path, page)) => self.page(&path, page, &mut queue)?,
                    Ok(Answer::End(reader, path, result)) => {
                        self.check()?;
                        idle.push(readers[reader].clone());
                        match result {
                            Ok(()) => {}
                            Err(error) if error.kind == VfsErrorKind::TooLarge => {
                                return Err(error);
                            }
                            Err(error) => {
                                tracing::debug!(%error, "a folder below is left out");
                                unread.push(path);
                            }
                        }
                    }
                    Err(_) => return Err(VfsErrorKind::Other.into()),
                }
            }
        })
    }

    fn files(&mut self) -> Result<(), VfsError> {
        let found = self.builder.len() as u32;
        self.read_stats(ListState::Listing { found })?;
        self.publish(ListState::Complete, true);
        Ok(())
    }

    fn page(
        &mut self,
        path: &VPath,
        page: ListPage,
        queue: &mut VecDeque<VPath>,
    ) -> Result<(), VfsError> {
        self.check()?;
        let folder = self.builder.folder(path);
        let view = &self.request.view;
        for entry in page.entries {
            self.found += 1;
            let flags = entry.stat.flags;
            if view.subfolders
                && entry.stat.kind == MediaKind::Folder
                // A link can lead back up.
                && !flags.contains(EntryFlags::SYMLINK)
                && (view.hidden || !flags.contains(EntryFlags::HIDDEN))
            {
                queue.push_back(join(path, &entry.name));
            }
            if let Some(known) = self.known.get(&folder) {
                if let Some(&slot) = known.names.get(&entry.name) {
                    self.see(slot, entry.stat);
                    continue;
                }
                if !known.folded.is_empty()
                    && let Some(&slot) = known.folded.get(&fold(&entry.name.display()))
                {
                    self.respelled.push((folder, slot, entry));
                    continue;
                }
            }
            self.add(folder, &entry)?;
        }
        self.publish_batch();
        Ok(())
    }

    fn see(&mut self, slot: u32, stat: Stat) {
        self.seen[slot as usize] = true;
        self.changed |= self.builder.update(slot, stat);
    }

    fn add(&mut self, folder: u32, entry: &Entry) -> Result<(), VfsError> {
        self.changed = true;
        self.builder.add(folder, &entry.name, entry.stat).map(drop)
    }

    fn settle_spelling(&mut self) -> Result<(), VfsError> {
        for (folder, slot, entry) in std::mem::take(&mut self.respelled) {
            if self.seen[slot as usize] {
                self.add(folder, &entry)?;
            } else {
                self.builder.respell(slot, folder, &entry.name)?;
                self.changed = true;
                self.see(slot, entry.stat);
            }
        }
        Ok(())
    }

    fn publish_batch(&mut self) {
        let len = self.builder.len();
        let due = match self.next {
            None => self.found >= STEPS[0] || self.begun.elapsed() >= FIRST_BATCH,
            Some(next) => len >= next,
        };
        if !due {
            return;
        }
        self.next = Some(next_step(len));
        let new = order(&*self.builder.store, &self.builder.keys, &self.request.view);
        // Also compares the number of slots, so new entries that are not shown count too.
        if new != self.order {
            let found = new.order.len() as u32;
            self.order = new;
            self.publish(ListState::Listing { found }, false);
        }
    }

    /// Marks what was known and is gone now, except below the folders `unread`.
    fn remove_missing(&mut self, unread: &[VPath]) -> Result<(), VfsError> {
        for slot in 0..self.seen.len() as u32 {
            if self.seen[slot as usize] {
                continue;
            }
            let location = self.builder.store.location(slot);
            if let Some(location) = &location {
                if unread.iter().any(|folder| is_below(&location.path, folder)) {
                    continue;
                }
                // The listing can have the file under another name, a long one or another
                // Unicode form.
                if self.builder.flags(slot).contains(EntryFlags::OPENED) {
                    self.check()?;
                    match self.storage.stat(&location.path, self.cancel) {
                        Ok(stat) => {
                            if !stat.flags.contains(EntryFlags::SYMLINK)
                                && let Some(path) = location.path.as_local()
                            {
                                self.join_twin(slot, path)?;
                            }
                            self.see(slot, stat);
                            continue;
                        }
                        Err(error) if error.kind != VfsErrorKind::NotFound => continue,
                        Err(_) => {}
                    }
                }
            }
            self.changed = true;
            self.builder.delete(slot);
            self.missing.push(slot);
        }
        Ok(())
    }

    /// A file that is gone and a new one with the same date and size are one file with another name.
    /// It keeps its slot, so it stays chosen and in focus. The watcher can tell of the rename only
    /// after this listing has seen it.
    fn join_renamed(&mut self) -> Result<(), VfsError> {
        let missing = std::mem::take(&mut self.missing);
        let first = self.seen.len() as u32;
        let new: Vec<u32> = (first..self.builder.len() as u32).collect();
        if missing.is_empty() || new.is_empty() || self.storage.place() != PlaceId::LOCAL {
            return Ok(());
        }
        // The slot that is gone and the new one, while there is only one of each.
        let mut same: HashMap<(i64, u64), [Vec<u32>; 2]> = HashMap::new();
        for (side, slots) in [missing, new].into_iter().enumerate() {
            let may_ask = side == 1 && slots.len() <= RENAMES;
            for slot in slots {
                self.check()?;
                let Some(row) = self.builder.store.row(slot) else {
                    continue;
                };
                let mut stat = (row.mtime_ns, row.size);
                if may_ask
                    && stat.0.is_none()
                    && let Some(at) = self.builder.store.location(slot)
                    && let Ok(found) = self.storage.stat(&at.path, self.cancel)
                {
                    stat = (found.mtime_ns, found.size);
                    self.builder.update(slot, found);
                }
                if let (Some(date), Some(size)) = stat {
                    same.entry((date, size)).or_default()[side].push(slot);
                }
            }
        }
        for sides in same.into_values() {
            let [Ok([old]), Ok([new])] = sides.map(<[u32; 1]>::try_from) else {
                continue;
            };
            let Some(at) = self.builder.store.location(new) else {
                continue;
            };
            let Some((folder, name)) = split(&at) else {
                continue;
            };
            let folder = self.builder.folder(&folder);
            let (mut stat, before) = (self.builder.stat(new), self.builder.stat(old));
            if stat.kind != before.kind {
                continue;
            }
            stat.flags |= before.flags & EntryFlags::OPENED;
            self.builder.respell(old, folder, &name)?;
            self.builder.set(old, stat);
            self.builder.delete(new);
        }
        Ok(())
    }

    /// The opened file `slot` takes the name that the listing has for it, and the entry that the
    /// listing has made goes.
    fn join_twin(&mut self, slot: u32, path: &Path) -> Result<(), VfsError> {
        let Some((folder, name)) = path.parent().zip(name_on_disk(path)) else {
            return Ok(());
        };
        let folder = VPath::local(folder);
        let listed = join(&folder, &name);
        let shown = name.display();
        let store = &self.builder.store;
        let twin = (0..self.builder.len() as u32).find(|twin| {
            let row = store.row(*twin).filter(|row| row.name == shown);
            *twin != slot
                && row.is_some_and(|row| !row.flags.contains(EntryFlags::DELETED))
                && store.location(*twin).is_some_and(|at| at.path == listed)
        });
        if let Some(twin) = twin {
            let folder = self.builder.folder(&folder);
            self.builder.respell(slot, folder, &name)?;
            self.builder.delete(twin);
            self.changed = true;
        }
        Ok(())
    }

    /// Asks for each size and date: first for what is on screen, then in display order and last for
    /// the rest. Shows them about once a second and leaves the order alone. True when something has
    /// changed.
    fn read_stats(&mut self, state: ListState) -> Result<bool, VfsError> {
        let place = self.storage.place();
        let shown = Arc::clone(&self.order.order);
        let rank = Arc::clone(&self.order.rank);
        let rest = (0..rank.len() as u32).filter(|slot| rank[*slot as usize] == u32::MAX);
        let mut all = shown.iter().copied().chain(rest);
        let mut asked = vec![false; rank.len()];
        let mut screen = 0..0;
        let mut on_screen = 0..0;
        let mut was_on_screen = false;
        let mut published = Instant::now();
        let (mut news, mut any) = (false, false);
        loop {
            self.check()?;
            let visible = self.request.visible.get();
            if visible != screen {
                on_screen = visible.start..visible.end.min(shown.len());
                screen = visible;
            }
            let is_new = |slot: &u32| !asked[*slot as usize];
            let next = on_screen.by_ref().map(|at| shown[at]).find(is_new);
            let has_screen =
                std::mem::replace(&mut was_on_screen, next.is_some()) && next.is_none();
            let Some(slot) = next.or_else(|| all.find(is_new)) else {
                break;
            };
            asked[slot as usize] = true;
            if news && (has_screen || published.elapsed() >= STATS_EVERY) {
                self.publish(state.clone(), false);
                published = Instant::now();
                news = false;
            }
            if self.builder.flags(slot).contains(EntryFlags::DELETED) {
                continue;
            }
            let location = self.builder.store.location(slot);
            let Some(location) = location.filter(|at| is_plain(at, place)) else {
                continue;
            };
            match self.storage.stat(&location.path, self.cancel) {
                Ok(stat) => news |= self.builder.update(slot, stat),
                Err(error) if error.kind == VfsErrorKind::NotFound => {
                    self.builder.delete(slot);
                    news = true;
                }
                Err(_) => {}
            }
            any |= news;
            self.changed |= news;
        }
        Ok(any)
    }

    fn publish(&mut self, state: ListState, sort: bool) {
        if sort {
            self.order = order(&*self.builder.store, &self.builder.keys, &self.request.view);
        }
        self.rev += 1;
        let store: Arc<dyn StoreView> = match &self.known_store {
            Some(known) if !self.changed => Arc::clone(known),
            _ => Arc::clone(&self.builder.store) as _,
        };
        (self.publish)(SetSnapshot {
            id: self.request.set,
            rev: self.rev,
            state,
            store,
            order: Arc::clone(&self.order.order),
            rank: Arc::clone(&self.order.rank),
        });
    }
}

/// What a reader of [`Listing::below`] has found.
enum Answer {
    Page(VPath, ListPage),
    /// The reader is free again.
    End(usize, VPath, Result<(), VfsError>),
}

struct StopAtEnd(Cancel);

impl Drop for StopAtEnd {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

/// The name in the folder of a file that was opened by its short name or by another Unicode form.
/// `None` when the path leads out of its folder.
fn name_on_disk(path: &Path) -> Option<Name> {
    let real = path.canonicalize().ok()?;
    let folder = path.parent()?;
    let folder = if folder.as_os_str().is_empty() {
        Path::new(".")
    } else {
        folder
    };
    let is_there = real.parent() == Some(&*folder.canonicalize().ok()?);
    let name = real.file_name().filter(|_| is_there)?;
    Some(name.to_owned().into())
}

#[cfg(test)]
mod tests;
