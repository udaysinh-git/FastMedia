//! Open sets: opening, listing, sorting and closing.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use fm_core::{
    Cancel, FirstScreen, GridSource, ItemId, ListState, Location, PlaceId, SetId, SetSnapshot,
    StoreView, VPath, VfsError, VfsErrorKind,
};
use fm_vfs::{FolderView, ListRequest, ListSource, OnScreen};

use super::{Core, Run};
use crate::thumbs::Memory;
use crate::{Command, Event, OpId, SetChange, is_remote_file};

pub(crate) struct Set {
    pub snapshot: Arc<SetSnapshot>,
    pub source: ListSource,
    pub view: FolderView,
    /// For the lister, which follows it.
    pub visible: OnScreen,
    run: u64,
    work: SetWork,
    /// The command that waits for the first entries. Until then nobody knows the set.
    opening: Option<OpId>,
    opened_by: OpId,
    pub memory: Memory,
}

enum SetWork {
    None,
    Listing(Cancel),
    /// True when the view has changed since.
    Arranging(bool),
}

impl Set {
    /// The interface does not know it yet.
    pub fn is_opening(&self) -> bool {
        self.opening.is_some()
    }

    /// No listing and no sorting goes on.
    pub fn is_idle(&self) -> bool {
        matches!(self.work, SetWork::None)
    }

    pub fn is_listing(&self) -> bool {
        matches!(self.work, SetWork::Listing(_))
    }

    pub fn stop(&self) {
        if let SetWork::Listing(cancel) = &self.work {
            cancel.cancel();
        }
    }
}

fn local(path: PathBuf) -> Location {
    Location {
        place: PlaceId::LOCAL,
        path: VPath::local(path),
        member: None,
    }
}

/// The folder of a file on a server.
fn remote_parent(file: &Location) -> Location {
    let path = file.path.as_bytes();
    let end = path.iter().rposition(|byte| *byte == b'/');
    Location {
        path: VPath::remote(&path[..end.unwrap_or(0).max(1)]),
        ..file.clone()
    }
}

impl Core {
    pub(super) fn command(&mut self, now: Duration, op: OpId, command: Command) {
        match command {
            Command::OpenFiles { files, focus } => self.open_files(now, op, files, focus),
            Command::OpenFolder { at, view, first } => self.open_folder(op, at, view, first),
            Command::OpenUrl { url, view, first } => match self.outside.resolve(&url) {
                Ok(at) if is_remote_file(&url) => {
                    let folder = remote_parent(&at);
                    self.open_located(now, op, vec![at], Some(folder), 0);
                }
                Ok(at) => self.open_folder(op, at, view, first),
                Err(error) => {
                    let error = Arc::new(error);
                    self.out.changes.push(Event::OpenFailed { op, error });
                }
            },
            Command::SetView { set, view } => self.set_view(set, view),
            Command::OpenItems { set, items, focus } => {
                self.open_items(now, op, set, &items, focus);
            }
            Command::SetSort { set, sort } => self.change_view(set, |view| view.sort = sort),
            Command::SetFilter { set, query } => self.change_view(set, |view| view.filter = query),
            Command::Refresh { set } => {
                for ((item, _), id) in &self.items {
                    if item.set == set
                        && let Some(picture) = self.pics.get_mut(id)
                    {
                        picture.forget_error();
                        picture.full_failed = false;
                    }
                }
                self.refresh_thumbs(set);
                self.hold_nothing(set);
                self.list(set);
            }
            Command::AcceptPending { set } => self.accept_pending(set),
            Command::HoldAdditions { set, hold } => self.hold_additions(set, hold),
            Command::Watch(on) => self.set_watching(on),
            // `Engine::send` gives them to `ops`.
            Command::File(_) | Command::AnswerConflict { .. } | Command::PauseOp(_) => {}
            Command::CloseSet(set) => self.close(set),
            Command::StopListing { set } => self.stop_listing(set),
            Command::CancelOp(op) => {
                let runs = self.sets.iter().find(|(_, set)| set.opened_by == op);
                if let Some((&id, _)) = runs {
                    self.stop_listing(id);
                }
            }
        }
    }

    /// What was found so far stays.
    fn stop_listing(&mut self, id: SetId) {
        let Some(set) = self.sets.get(&id).filter(|set| set.is_listing()) else {
            return;
        };
        set.stop();
        let run = Run {
            set: id,
            number: set.run,
        };
        self.watch.again.remove(&id);
        self.list_ended(run, Err(VfsErrorKind::Cancelled.into()));
    }

    fn open_files(&mut self, now: Duration, op: OpId, files: Vec<PathBuf>, focus: usize) {
        if files.is_empty() {
            let error = Arc::new(VfsErrorKind::NotFound.into());
            self.out.changes.push(Event::OpenFailed { op, error });
            return;
        }
        let parent = match &files[..] {
            [file] => file.parent().map(|parent| local(parent.to_owned())),
            _ => None,
        };
        let files = files.into_iter().map(local).collect();
        self.open_located(now, op, files, parent, focus);
    }

    /// Items that are gone in the meantime are left out.
    fn open_items(&mut self, now: Duration, op: OpId, set: SetId, items: &[ItemId], focus: usize) {
        let store = self.sets.get(&set).map(|set| &set.snapshot.store);
        let files = store.into_iter().flat_map(|store| {
            let slots = items.iter().filter(|item| item.set == set);
            slots.filter_map(|item| store.location(item.slot))
        });
        let files: Vec<_> = files.collect();
        if files.is_empty() {
            let error = Arc::new(VfsErrorKind::NotFound.into());
            self.out.changes.push(Event::OpenFailed { op, error });
        } else {
            self.open_located(now, op, files, None, focus);
        }
    }

    fn open_folder(
        &mut self,
        op: OpId,
        at: Location,
        view: FolderView,
        first: Option<FirstScreen>,
    ) {
        let set = self.add_set(op, ListSource::Folder(at), view, &[]);
        if let Some(entry) = self.sets.get_mut(&set) {
            entry.opening = Some(op);
            if let Some(first) = &first {
                entry.visible.set(first.items.clone());
            }
            entry.memory.first = first;
        }
        self.list(set);
        self.ask_store(set);
    }

    /// At least one file. With a folder the set is that folder, else it is these files.
    fn open_located(
        &mut self,
        now: Duration,
        op: OpId,
        files: Vec<Location>,
        folder: Option<Location>,
        focus: usize,
    ) {
        let focus = focus.min(files.len() - 1);
        let source = match folder {
            Some(folder) => ListSource::Folder(folder),
            None => ListSource::Files(files.clone()),
        };
        let view = FolderView {
            media_only: true,
            ..FolderView::default()
        };
        let set = self.add_set(op, source, view, &files);
        let item = ItemId {
            set,
            slot: u32::try_from(focus).unwrap_or_default(),
        };
        self.show(set);
        self.out.changes.push(Event::SetOpened {
            op,
            set,
            focus: Some(item),
        });
        self.expect(now, item);
        self.list(set);
    }

    fn add_set(
        &mut self,
        op: OpId,
        source: ListSource,
        view: FolderView,
        files: &[Location],
    ) -> SetId {
        let id = SetId(self.next_id() as u32);
        let set = Set {
            snapshot: Arc::new(self.outside.known_files(id, files)),
            source,
            view,
            visible: OnScreen::default(),
            run: 0,
            work: SetWork::None,
            opening: None,
            opened_by: op,
            memory: Memory::default(),
        };
        self.sets.insert(id, set);
        id
    }

    /// Hands the snapshot to the interface.
    fn show(&mut self, id: SetId) {
        if let Some(set) = self.sets.get(&id) {
            let snapshot = Some(Arc::clone(&set.snapshot));
            self.out.changes.sets.insert(id, snapshot);
        }
    }

    /// Lists again and keeps what is known. Ends a run that is still going on.
    pub(super) fn list(&mut self, id: SetId) {
        self.runs += 1;
        let Some(set) = self.sets.get_mut(&id) else {
            return;
        };
        set.stop();
        set.run = self.runs;
        let cancel = Cancel::new();
        set.work = SetWork::Listing(cancel.clone());
        let request = ListRequest {
            set: id,
            source: set.source.clone(),
            view: set.view.clone(),
            known: Some((*set.snapshot).clone()),
            visible: set.visible.clone(),
        };
        let run = Run {
            set: id,
            number: set.run,
        };
        self.out.lists.push((run, request, cancel));
    }

    fn set_view(&mut self, id: SetId, view: FolderView) {
        let Some(set) = self.sets.get_mut(&id) else {
            return;
        };
        // Sorting is not enough when other folders have to be read.
        let looks_below = |view: &FolderView| (view.subfolders, view.subfolders && view.hidden);
        if looks_below(&set.view) != looks_below(&view) {
            set.view = view;
            self.hold_nothing(id);
            self.list(id);
        } else {
            self.change_view(id, |old| *old = view);
        }
    }

    fn change_view(&mut self, id: SetId, change: impl FnOnce(&mut FolderView)) {
        let Some(set) = self.sets.get_mut(&id) else {
            return;
        };
        let old = set.view.clone();
        change(&mut set.view);
        if set.view == old {
            return;
        }
        match &mut set.work {
            // The lister sorts what it finds, so it has to know the new order.
            SetWork::Listing(_) => self.list(id),
            SetWork::Arranging(changed) => *changed = true,
            SetWork::None => self.arrange(id),
        }
    }

    pub(super) fn arrange(&mut self, id: SetId) {
        self.runs += 1;
        if let Some(set) = self.sets.get_mut(&id) {
            set.run = self.runs;
            set.work = SetWork::Arranging(false);
            let run = Run {
                set: id,
                number: set.run,
            };
            let snapshot = Arc::clone(&set.snapshot);
            self.out.arrange.push((run, snapshot, set.view.clone()));
        }
    }

    fn is_current(&self, run: Run) -> bool {
        self.sets
            .get(&run.set)
            .is_some_and(|set| set.run == run.number)
    }

    pub(super) fn listed(&mut self, run: Run, snapshot: SetSnapshot) {
        if self.is_current(run)
            && let Some(snapshot) = self.hold_back(run.set, snapshot)
        {
            self.install(run.set, snapshot);
        }
    }

    pub(super) fn arranged(&mut self, run: Run, snapshot: SetSnapshot) {
        if !self.is_current(run) {
            return;
        }
        self.all_shown(run.set, &snapshot);
        self.install(run.set, snapshot);
        let Some(set) = self.sets.get_mut(&run.set) else {
            return;
        };
        let again = matches!(set.work, SetWork::Arranging(true));
        set.work = SetWork::None;
        if again {
            self.arrange(run.set);
        }
    }

    pub(super) fn list_ended(&mut self, run: Run, result: Result<(), VfsError>) {
        if !self.is_current(run) {
            return;
        }
        // Later answers of the same run are out of date.
        self.runs += 1;
        let Some(set) = self.sets.get_mut(&run.set) else {
            return;
        };
        set.run = self.runs;
        set.work = SetWork::None;
        let Err(error) = result else {
            // Also an empty folder that the lister had nothing to say about.
            set.memory.listed = true;
            return;
        };
        let error = Arc::new(error);
        if let Some(op) = set.opening.filter(|_| !set.memory.listed) {
            self.sets.remove(&run.set);
            self.out.changes.push(Event::OpenFailed { op, error });
        } else {
            let snapshot = SetSnapshot {
                rev: set.snapshot.rev + 1,
                state: ListState::Partial(error),
                ..(*set.snapshot).clone()
            };
            self.install(run.set, snapshot);
        }
    }

    /// Tells the interface about folders that have something to show.
    pub(super) fn show_opened(&mut self, now: Duration) {
        let listed = self.sets.iter().filter(|(_, set)| set.memory.listed);
        let listed = listed.filter_map(|(id, set)| Some((*id, set.opening?)));
        let listed: Vec<(SetId, OpId)> = listed.collect();
        for (id, op) in listed {
            if self.may_show(id, now)
                && let Some(set) = self.sets.get_mut(&id)
            {
                set.opening = None;
                self.announce(id, op);
            }
        }
    }

    fn announce(&mut self, set: SetId, op: OpId) {
        self.show(set);
        self.out.changes.push(Event::SetOpened {
            op,
            set,
            focus: None,
        });
    }

    fn install(&mut self, id: SetId, mut snapshot: SetSnapshot) {
        let Some(set) = self.sets.get_mut(&id) else {
            return;
        };
        let old = &set.snapshot;
        snapshot.rev = snapshot.rev.max(old.rev + 1);
        let change = if snapshot.rank.len() > old.rank.len() {
            SetChange::Appended
        } else if snapshot.order != old.order {
            SetChange::Reordered
        } else if !same_store(&snapshot.store, &old.store) {
            SetChange::Patched
        } else {
            SetChange::State
        };
        let rev = snapshot.rev;
        set.snapshot = Arc::new(snapshot);
        if set.opening.is_some() {
            set.memory.listed = true;
            return;
        }
        self.show(id);
        let set = id;
        self.out
            .changes
            .push(Event::SetChanged { set, rev, change });
        self.compare_versions(id);
        self.check_thumb_versions(id);
    }

    fn compare_versions(&mut self, id: SetId) {
        let Some(set) = self.sets.get(&id) else {
            return;
        };
        let store = Arc::clone(&set.snapshot.store);
        let known = self.items.iter().filter(|((item, _), _)| item.set == id);
        let seen: Vec<_> = known
            .filter_map(|((item, _), pic)| Some((*pic, store.version(item.slot)?)))
            .collect();
        for (pic, version) in seen {
            self.check_version(pic, &version);
        }
    }

    fn close(&mut self, id: SetId) {
        let Some(set) = self.sets.remove(&id) else {
            return;
        };
        set.stop();
        self.out.changes.sets.insert(id, None);
        self.close_thumbs(id);
        self.views
            .retain(|view| view.id.is_some() || !view.is_in(id));
        let mut gone = Vec::new();
        self.items.retain(|(item, _), pic| {
            if item.set == id {
                gone.push(*pic);
            }
            item.set != id
        });
        for pic in gone {
            let Some(picture) = self.pics.get_mut(&pic) else {
                continue;
            };
            picture.items.retain(|item| item.set != id);
            if picture.items.is_empty() {
                self.forget(pic);
            }
        }
    }

    /// Position, number of items and whether the end leads to the start.
    pub(super) fn place_in_set(&self, item: ItemId) -> Option<(usize, usize, bool)> {
        let snapshot = &self.sets.get(&item.set)?.snapshot;
        let whole = matches!(snapshot.state, ListState::Complete);
        Some((snapshot.index_of(item)?, snapshot.len(), whole))
    }
}

fn same_store(a: &Arc<dyn StoreView>, b: &Arc<dyn StoreView>) -> bool {
    std::ptr::addr_eq(Arc::as_ptr(a), Arc::as_ptr(b))
}
