//! Listings of a place that exists only in memory. Its paths have the form of a server.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering as Atomic};
use std::sync::{Condvar, Mutex};

use fm_core::{ByteSource, GridSource, ItemDetails, ItemId, PlaceId, Version};
use proptest::prelude::*;

use super::*;
use crate::storage::Caps;

const SET: SetId = SetId(7);
const PLACE: PlaceId = PlaceId(3);

#[derive(Clone, Default)]
struct Fake {
    folders: HashMap<String, Vec<Entry>>,
    /// Files that `stat` finds although no listing has them.
    unlisted: Vec<String>,
    caps: Caps,
    page: usize,
    /// The listing of this folder fails after its last page.
    broken: Option<String>,
    /// Cancels after so many pages.
    cancel_after: Option<usize>,
    stats: Arc<AtomicUsize>,
    /// Folders below wait for each other, until this many are read at the same time.
    together: Option<Arc<Together>>,
}

struct Together {
    wanted: usize,
    /// Those that are read now, and the most so far.
    count: Mutex<[usize; 2]>,
    changed: Condvar,
}

fn file(name: &str, size: u64, mtime_ns: i64) -> Entry {
    Entry {
        name: name.as_bytes().into(),
        stat: Stat {
            kind: MediaKind::from_name(name),
            size: Some(size),
            mtime_ns: Some(mtime_ns),
            flags: EntryFlags::empty(),
        },
    }
}

fn folder(name: &str) -> Entry {
    let mut entry = file(name, 0, 5);
    (entry.stat.kind, entry.stat.size) = (MediaKind::Folder, None);
    entry
}

impl Fake {
    fn new(entries: Vec<Entry>) -> Self {
        Self {
            folders: HashMap::from([("top".to_owned(), entries)]),
            caps: Caps {
                stats_in_list: true,
                ..Caps::default()
            },
            page: 50,
            ..Self::default()
        }
    }

    fn of(names: &[&str]) -> Self {
        Self::new(names.iter().map(|name| file(name, 1, 1)).collect())
    }

    fn top(&mut self) -> &mut Vec<Entry> {
        self.folders.get_mut("top").unwrap()
    }
}

impl Storage for Fake {
    fn place(&self) -> PlaceId {
        PLACE
    }

    fn caps(&self) -> Caps {
        self.caps
    }

    fn list(
        &self,
        folder: &VPath,
        opts: ListOpts,
        cancel: &Cancel,
        page: &mut dyn FnMut(ListPage) -> Result<(), VfsError>,
    ) -> Result<(), VfsError> {
        let path = folder.to_string_lossy();
        if let Some(together) = self.together.as_ref().filter(|_| path != "top") {
            let mut count = together.count.lock().unwrap();
            count[0] += 1;
            count[1] = count[1].max(count[0]);
            together.changed.notify_all();
            let waits = |count: &mut [usize; 2]| count[1] < together.wanted;
            let patience = Duration::from_secs(10);
            let waited = together.changed.wait_timeout_while(count, patience, waits);
            waited.unwrap().0[0] -= 1;
        }
        let entries = self.folders.get(&*path).ok_or(VfsErrorKind::NotFound)?;
        for (n, entries) in entries.chunks(self.page).enumerate() {
            if self.cancel_after == Some(n) {
                cancel.cancel();
            }
            let mut entries = entries.to_vec();
            if !self.caps.stats_in_list && !opts.stats {
                for entry in &mut entries {
                    (entry.stat.size, entry.stat.mtime_ns) = (None, None);
                }
            }
            page(ListPage { entries })?;
        }
        if self.broken.as_deref() == Some(&*path) {
            return Err(VfsErrorKind::ConnectionLost.into());
        }
        Ok(())
    }

    fn stat(&self, path: &VPath, _: &Cancel) -> Result<Stat, VfsError> {
        self.stats.fetch_add(1, Atomic::Relaxed);
        let path = path.to_string_lossy();
        let (folder, name) = path.rsplit_once('/').unwrap();
        if self.unlisted.iter().any(|known| *known == path) {
            return Ok(file(name, 9, 9).stat);
        }
        let entries = self.folders.get(folder).ok_or(VfsErrorKind::NotFound)?;
        let entry = entries.iter().find(|entry| entry.name.display() == name);
        Ok(entry.ok_or(VfsErrorKind::NotFound)?.stat)
    }

    fn open(&self, _: &VPath, _: u64, _: &Cancel) -> Result<Arc<dyn ByteSource>, VfsError> {
        Err(VfsErrorKind::Unsupported.into())
    }
}

fn at(path: &str) -> Location {
    Location {
        place: PLACE,
        path: VPath::remote(path),
        member: None,
    }
}

fn request(known: Option<SetSnapshot>, view: FolderView) -> ListRequest {
    ListRequest {
        set: SET,
        source: ListSource::Folder(at("top")),
        view,
        known,
        visible: OnScreen::default(),
    }
}

fn run(fake: &Fake, request: &ListRequest) -> (Vec<SetSnapshot>, Result<(), VfsError>) {
    let mut all: Vec<SetSnapshot> = Vec::new();
    let result = list_storage(fake, request, &Cancel::new(), &mut |snapshot| {
        check(&snapshot);
        let before = all.last().or(request.known.as_ref());
        if let Some(before) = before {
            assert!(snapshot.rev > before.rev);
            assert!(snapshot.rank.len() >= before.rank.len());
            for slot in 0..before.rank.len() as u32 {
                let same = fold(before.store.row(slot).unwrap().name)
                    == fold(snapshot.store.row(slot).unwrap().name);
                assert!(same, "a slot has moved");
            }
        }
        all.push(snapshot);
    });
    (all, result)
}

fn last(fake: &Fake, request: &ListRequest) -> SetSnapshot {
    let (mut all, result) = run(fake, request);
    result.unwrap();
    all.pop().unwrap()
}

/// `order` and `rank` say the same.
fn check(set: &SetSnapshot) {
    let shown = set.rank.iter().filter(|rank| **rank != u32::MAX).count();
    assert_eq!(shown, set.len());
    for index in 0..set.len() {
        assert_eq!(set.index_of(set.item_at(index).unwrap()), Some(index));
    }
}

fn names(set: &SetSnapshot) -> Vec<String> {
    (0..set.len())
        .map(|index| {
            let row = set.row(set.item_at(index).unwrap()).unwrap();
            row.name.to_owned()
        })
        .collect()
}

fn sorted_by(key: SortKey, descending: bool) -> FolderView {
    FolderView {
        sort: Sort {
            key,
            descending,
            folders_first: true,
        },
        ..FolderView::default()
    }
}

#[test]
fn a_folder_comes_in_natural_order() {
    let mut fake = Fake::of(&["b10.png", "B2.png", "a.txt"]);
    fake.top().push(folder("z"));
    let set = last(&fake, &request(None, FolderView::default()));
    assert_eq!(names(&set), ["z", "a.txt", "B2.png", "b10.png"]);
    assert!(matches!(set.state, ListState::Complete));
    let item = set.item_at(2).unwrap();
    assert_eq!(set.store.location(item.slot), Some(at("top/B2.png")));
    let version = Version {
        size: Some(1),
        mtime_ns: Some(1),
        etag: None,
    };
    assert_eq!(set.store.version(item.slot), Some(version));
    assert_eq!(set.store.row(99), None);
    assert_eq!(set.store.location(99), None);
}

#[test]
fn the_opened_file_keeps_its_slot() {
    let fake = Fake::of(&["a.jpg", "b.jpg", "c.txt", "d.jpg"]);
    for (name, order) in [
        ("b.jpg", vec!["a.jpg", "b.jpg", "d.jpg"]),
        // Opened by name, so it stays although no viewer is known for it.
        ("c.txt", vec!["a.jpg", "b.jpg", "c.txt", "d.jpg"]),
    ] {
        let known = known_files(SET, &[at(&format!("top/{name}"))]);
        assert_eq!(names(&known), [name]);
        let view = FolderView {
            media_only: true,
            ..FolderView::default()
        };
        let set = last(&fake, &request(Some(known), view.clone()));
        assert_eq!(names(&set), order);
        let first = ItemId { set: SET, slot: 0 };
        assert_eq!(set.row(first).unwrap().name, name);
        assert_eq!(set.row(first).unwrap().size, Some(1));

        let again = last(&fake, &request(Some(set.clone()), view.clone()));
        assert_eq!(names(&again), order);
        assert!(Arc::ptr_eq(&again.store, &set.store), "nothing has changed");
        assert_eq!(names(&arrange(&again, &view)), order);
    }
}

#[test]
fn batches_grow() {
    let names: Vec<String> = (0..5_000).map(|n| format!("{n}.jpg")).collect();
    let fake = Fake::new(names.iter().map(|name| file(name, 1, 1)).collect());
    let (all, result) = run(&fake, &request(None, FolderView::default()));
    result.unwrap();
    let lens: Vec<usize> = all.iter().map(SetSnapshot::len).collect();
    // The first one can come earlier, after 10 ms.
    assert!(lens[0] <= 300, "{lens:?}");
    assert_eq!(lens[lens.len() - 3..], [1_000, 4_000, 5_000]);
    for set in &all[..all.len() - 1] {
        let found = set.len() as u32;
        assert!(matches!(set.state, ListState::Listing { found: n } if n == found));
    }
}

#[test]
fn steps_have_no_end() {
    let mut steps = vec![next_step(0)];
    while steps.len() < 8 {
        steps.push(next_step(*steps.last().unwrap()));
    }
    let expected = [256, 1_000, 4_000, 16_000, 64_000, 100_000, 200_000, 300_000];
    assert_eq!(steps, expected);
}

#[test]
fn a_second_listing_patches_the_first() {
    let mut fake = Fake::of(&["a.jpg", "b.jpg", "c.jpg"]);
    let first = last(&fake, &request(None, FolderView::default()));
    let slot = |set: &SetSnapshot, name: &str| {
        let slots = 0..set.rank.len() as u32;
        slots
            .rev()
            .find(|slot| set.store.row(*slot).unwrap().name == name)
            .unwrap()
    };
    fake.top().remove(0);
    fake.top()[0].stat.size = Some(2);
    fake.top().push(file("0.jpg", 1, 1));
    let second = last(&fake, &request(Some(first.clone()), FolderView::default()));
    assert_eq!(names(&second), ["0.jpg", "b.jpg", "c.jpg"]);
    assert_eq!(slot(&second, "b.jpg"), slot(&first, "b.jpg"));
    let b = second.store.row(slot(&second, "b.jpg")).unwrap();
    assert_eq!(b.size, Some(2));
    let gone = second.store.row(slot(&second, "a.jpg")).unwrap();
    assert!(gone.flags.contains(EntryFlags::DELETED));
    // The old snapshot is as it was.
    assert_eq!(names(&first), ["a.jpg", "b.jpg", "c.jpg"]);

    // A slot is never used again.
    fake.top().push(file("a.jpg", 1, 1));
    let third = last(&fake, &request(Some(second), FolderView::default()));
    assert_eq!(names(&third), ["0.jpg", "a.jpg", "b.jpg", "c.jpg"]);
    assert_eq!(slot(&third, "a.jpg"), 4);
}

#[test]
fn a_file_renamed_between_two_listings_keeps_its_slot() {
    let folder = tempfile::tempdir().unwrap();
    let path = |name: &str| folder.path().join(name);
    for (name, text) in [("a.jpg", "1"), ("b.jpg", "22"), ("c.jpg", "333")] {
        std::fs::write(path(name), text).unwrap();
    }
    let list = |known: Option<SetSnapshot>| {
        let source = ListSource::Folder(Location {
            place: PlaceId::LOCAL,
            path: VPath::local(folder.path()),
            member: None,
        });
        let request = ListRequest {
            source,
            ..request(known, FolderView::default())
        };
        let mut last = None;
        let publish = &mut |set| last = Some(set);
        LocalLister.list(&request, &Cancel::new(), publish).unwrap();
        last.unwrap()
    };
    let first = list(None);
    std::fs::rename(path("b.jpg"), path("z.jpg")).unwrap();
    std::fs::remove_file(path("c.jpg")).unwrap();
    std::fs::write(path("new.jpg"), "4444").unwrap();
    let second = list(Some(first.clone()));
    let slot = |set: &SetSnapshot, name: &str| {
        let slots = 0..set.rank.len() as u32;
        let shown = |slot: &u32| set.rank[*slot as usize] != u32::MAX;
        let mut slots = slots.filter(shown);
        slots.find(|slot| set.store.row(*slot).unwrap().name == name)
    };
    assert_eq!(names(&second), ["a.jpg", "new.jpg", "z.jpg"]);
    assert_eq!(slot(&second, "a.jpg"), slot(&first, "a.jpg"));
    assert_eq!(slot(&second, "z.jpg"), slot(&first, "b.jpg"));
    let renamed = slot(&second, "z.jpg").unwrap();
    let at = second.store.location(renamed).unwrap();
    assert_eq!(at.path, VPath::local(path("z.jpg")));
    let third = list(Some(second.clone()));
    assert_eq!(slot(&third, "z.jpg"), Some(renamed));
    assert_eq!(third.order, second.order);
}

#[test]
fn another_spelling_is_the_same_file() {
    let mut fake = Fake::of(&["A.jpg", "b.jpg"]);
    fake.caps.ignores_case = true;
    let known = || Some(known_files(SET, &[at("top/a.JPG")]));
    let set = last(&fake, &request(known(), FolderView::default()));
    assert_eq!(names(&set), ["A.jpg", "b.jpg"]);
    assert_eq!(set.order[0], 0);
    assert_eq!(set.store.location(0), Some(at("top/A.jpg")));

    // A folder can tell capitals apart all the same.
    fake.top().push(file("a.JPG", 5, 1));
    let set = last(&fake, &request(known(), FolderView::default()));
    assert_eq!(names(&set), ["A.jpg", "a.JPG", "b.jpg"]);
    assert_eq!(set.store.row(0).unwrap().size, Some(5));

    fake.caps.ignores_case = false;
    fake.top().pop();
    let set = last(&fake, &request(known(), FolderView::default()));
    assert_eq!(names(&set), ["A.jpg", "b.jpg"], "the opened file is gone");
}

#[test]
fn an_opened_file_that_exists_is_not_removed() {
    let mut fake = Fake::of(&["long name.jpg"]);
    fake.unlisted.push("top/LONGNA~1.JPG".into());
    let known = known_files(SET, &[at("top/LONGNA~1.JPG")]);
    let set = last(&fake, &request(Some(known), FolderView::default()));
    assert_eq!(names(&set), ["long name.jpg", "LONGNA~1.JPG"]);
    assert_eq!(set.store.row(0).unwrap().size, Some(9));
}

#[test]
fn sizes_come_after_the_names() {
    let mut fake = Fake::of(&["b.jpg", "a.jpg"]);
    fake.caps.stats_in_list = false;
    // A slow computer can publish a batch before the end.
    let complete = |request: &ListRequest| {
        let (mut all, result) = run(&fake, request);
        result.unwrap();
        all.retain(|set| matches!(set.state, ListState::Complete));
        all
    };
    let all = complete(&request(None, FolderView::default()));
    assert_eq!(all.len(), 2);
    for (set, size) in all.iter().zip([None, Some(1)]) {
        assert_eq!(names(set), ["a.jpg", "b.jpg"]);
        assert!(matches!(set.state, ListState::Complete));
        assert_eq!(set.store.row(0).unwrap().size, size);
        assert_eq!(set.store.version(0).is_some(), size.is_some());
    }
    // An unchanged folder keeps its store, and the sizes never go away in between.
    let again = complete(&request(all.last().cloned(), FolderView::default()));
    assert_eq!(again.len(), 1);
    assert!(Arc::ptr_eq(&again[0].store, &all[1].store));

    // The order by size asks for them at once.
    let asked = fake.stats.load(Atomic::Relaxed);
    let all = complete(&request(None, sorted_by(SortKey::Size, false)));
    assert_eq!(all.len(), 1);
    assert_eq!(fake.stats.load(Atomic::Relaxed), asked);
}

#[test]
fn sizes_of_what_is_on_screen_come_first() {
    let many: Vec<String> = (0..50).map(|n| format!("{n}.jpg")).collect();
    let mut fake = Fake::new(many.iter().map(|name| file(name, 1, 1)).collect());
    fake.caps.stats_in_list = false;
    let request = request(None, FolderView::default());
    request.visible.set(30..33);
    let (all, result) = run(&fake, &request);
    result.unwrap();
    let known = |set: &SetSnapshot| -> Vec<usize> {
        let size = |at: usize| set.store.row(set.order[at]).unwrap().size;
        (0..set.len()).filter(|at| size(*at).is_some()).collect()
    };
    let first = all.iter().map(known).find(|known| !known.is_empty());
    assert_eq!(first.unwrap(), [30, 31, 32]);
    assert_eq!(known(all.last().unwrap()).len(), 50);
    assert_eq!(fake.stats.load(Atomic::Relaxed), 50);
}

#[test]
fn a_film_that_was_opened_on_a_server_stays_one() {
    let fake = Fake::of(&["a.ts", "b.ts"]);
    let known = known_files(SET, &[at("top/a.ts")]);
    let set = last(&fake, &request(Some(known), FolderView::default()));
    assert_eq!(set.store.row(0).unwrap().kind, MediaKind::Video);
    assert_eq!(set.store.row(1).unwrap().kind, MediaKind::Other);
}

#[test]
fn errors_and_cancel() {
    let many: Vec<String> = (0..600).map(|n| format!("{n}.jpg")).collect();
    let mut fake = Fake::new(many.iter().map(|name| file(name, 1, 1)).collect());
    fake.broken = Some("top".into());
    // A file that is known already stays, since the rest of the folder was not read.
    let known = known_files(SET, &[at("top/x.jpg")]);
    let (all, result) = run(&fake, &request(Some(known), FolderView::default()));
    result.unwrap();
    let end = all.last().unwrap();
    assert_eq!(end.len(), 601);
    assert!(matches!(&end.state, ListState::Partial(e) if e.kind == VfsErrorKind::ConnectionLost));

    fake.broken = None;
    fake.cancel_after = Some(3);
    let (all, result) = run(&fake, &request(None, FolderView::default()));
    assert_eq!(result.unwrap_err().kind, VfsErrorKind::Cancelled);
    assert!(all.iter().all(|set| set.len() < 200));

    let missing = Fake::default();
    let (all, result) = run(&missing, &request(None, FolderView::default()));
    assert_eq!(result.unwrap_err().kind, VfsErrorKind::NotFound);
    assert!(all.is_empty());

    let mut elsewhere = request(None, FolderView::default());
    elsewhere.source = ListSource::Folder(Location {
        place: PlaceId::LOCAL,
        ..at("top")
    });
    let (_, result) = run(&fake, &elsewhere);
    assert_eq!(result.unwrap_err().kind, VfsErrorKind::Unsupported);
}

#[test]
fn folders_below() {
    let mut fake = Fake::of(&["b.jpg"]);
    let mut link = folder("link");
    link.stat.flags = EntryFlags::SYMLINK;
    let mut hidden = folder("hidden");
    hidden.stat.flags = EntryFlags::HIDDEN;
    fake.top()
        .extend([folder("in"), folder("broken"), link, hidden]);
    for name in ["in", "link", "hidden"] {
        let path = format!("top/{name}");
        fake.folders.insert(path, vec![file("b.jpg", 1, 1)]);
    }
    let one = vec![file("part.jpg", 1, 1)];
    fake.folders.insert("top/broken".into(), one);
    let view = FolderView {
        subfolders: true,
        media_only: true,
        ..FolderView::default()
    };
    let set = last(&fake, &request(None, view.clone()));
    let paths = |set: &SetSnapshot| -> Vec<String> {
        let slots = set.order.iter();
        slots
            .map(|slot| set.store.location(*slot).unwrap())
            .map(|location| location.path.to_string_lossy().into_owned())
            .collect()
    };
    let all = ["top/b.jpg", "top/in/b.jpg", "top/broken/part.jpg"];
    assert_eq!(paths(&set), all);

    // What a folder held stays while it cannot be read, and goes when the folder is gone.
    fake.folders.insert("top/broken".into(), Vec::new());
    fake.broken = Some("top/broken".into());
    let set = last(&fake, &request(Some(set), view.clone()));
    assert_eq!(paths(&set), all);
    fake.top().retain(|entry| entry.name.display() != "broken");
    let set = last(&fake, &request(Some(set), view));
    assert_eq!(paths(&set), all[..2]);
}

#[test]
fn four_folders_below_are_read_at_the_same_time() {
    let mut fake = Fake::of(&["a.jpg"]);
    let together = Arc::new(Together {
        wanted: 4,
        count: Mutex::default(),
        changed: Condvar::new(),
    });
    fake.together = Some(Arc::clone(&together));
    for n in 0..9 {
        fake.top().push(folder(&format!("{n}")));
        let mut entries = vec![file("b.jpg", 1, 1)];
        if n == 0 {
            entries.push(folder("deep"));
        }
        fake.folders.insert(format!("top/{n}"), entries);
    }
    let one = vec![file("c.jpg", 1, 1)];
    fake.folders.insert("top/0/deep".into(), one);
    let view = FolderView {
        subfolders: true,
        media_only: true,
        ..FolderView::default()
    };
    let set = last(&fake, &request(None, view));
    assert_eq!(set.len(), 11);
    assert_eq!(*together.count.lock().unwrap(), [0, 4]);
}

#[test]
fn files_opened_together_keep_their_order() {
    let fake = Fake::of(&["c.jpg", "a.jpg", "b.jpg", "other.jpg"]);
    let files = ["top/c.jpg", "top/gone.jpg", "top/a.jpg", "top/b.jpg"].map(at);
    for known in [None, Some(known_files(SET, &files))] {
        let request = ListRequest {
            source: ListSource::Files(files.to_vec()),
            ..request(known, FolderView::default())
        };
        let set = last(&fake, &request);
        assert_eq!(names(&set), ["c.jpg", "a.jpg", "b.jpg"]);
        assert_eq!(set.order[..], [0, 2, 3]);
        assert_eq!(set.store.row(2).unwrap().size, Some(1));
        let turned = arrange(&set, &sorted_by(SortKey::Name, true));
        assert_eq!(names(&turned), ["c.jpg", "b.jpg", "a.jpg"]);
        assert_eq!(
            names(&arrange(&turned, &FolderView::default())),
            names(&set)
        );
    }
}

#[test]
fn names_that_are_not_unicode_can_be_opened() {
    let mut entry = file("x", 1, 1);
    entry.name = (&b"\xff\xfe.jpg"[..]).into();
    let set = last(
        &Fake::new(vec![entry]),
        &request(None, FolderView::default()),
    );
    assert_eq!(names(&set), ["\u{fffd}\u{fffd}.jpg"]);
    let path = VPath::remote(*b"top/\xff\xfe.jpg");
    let location = set.store.location(0).unwrap();
    assert_eq!(location.path, path);
    let known = known_files(SET, &[location]);
    assert_eq!(known.store.location(0).unwrap().path, path);
    assert_eq!(names(&known), names(&set));
}

#[test]
fn filters_and_kinds() {
    let mut fake = Fake::of(&["Été 2.PNG", "été 1.jpg", "a.zip", "été.txt", "b.mp4"]);
    let mut hidden = file("été 3.jpg", 1, 1);
    hidden.stat.flags = EntryFlags::HIDDEN;
    fake.top().extend([hidden, folder("dir")]);
    let set = last(&fake, &request(None, FolderView::default()));
    let mut view = FolderView {
        filter: "ÉTÉ".into(),
        ..FolderView::default()
    };
    assert_eq!(
        names(&arrange(&set, &view)),
        ["été 1.jpg", "Été 2.PNG", "été.txt"]
    );
    view.media_only = true;
    view.hidden = true;
    let found = arrange(&set, &view);
    check(&found);
    assert_eq!(names(&found), ["été 1.jpg", "Été 2.PNG", "été 3.jpg"]);
    let by_kind = arrange(&set, &sorted_by(SortKey::Kind, false));
    let expected = ["dir", "été 1.jpg", "Été 2.PNG", "b.mp4", "a.zip", "été.txt"];
    assert_eq!(names(&by_kind), expected);
}

/// The grid has to change within 50 ms of a letter.
#[test]
fn a_letter_typed_over_100_000_names_does_not_wait() {
    let kinds = ["jpg", "png", "mp4", "mp3", "txt"];
    let names = (0..100_000).map(|n| format!("Picture {n:06} of the trip.{}", kinds[n % 5]));
    let entries = names.map(|name| file(&name, 1, 1)).collect();
    let set = last(&Fake::new(entries), &request(None, FolderView::default()));
    let mut view = FolderView::default();
    for typed in ["p", "pi", "9", "99", "nothing"] {
        view.filter = typed.to_owned();
        let begun = Instant::now();
        let found = arrange(&set, &view);
        let took = begun.elapsed();
        let shown = names_with(typed);
        assert_eq!(found.len(), shown, "{typed}");
        // Without optimization it takes many times as long.
        let limit = if cfg!(debug_assertions) { 3_000 } else { 40 };
        assert!(took < Duration::from_millis(limit), "{typed}: {took:?}");
    }
    view.filter.clear();
    view.kinds = Kinds::default().with(MediaKind::Video);
    assert_eq!(arrange(&set, &view).len(), 20_000);
}

fn names_with(typed: &str) -> usize {
    match typed {
        "nothing" => 0,
        digits if digits.starts_with('9') => {
            let has = |n: &usize| format!("{n:06}").contains(digits);
            (0..100_000).filter(has).count()
        }
        _ => 100_000,
    }
}

/// Two items with a rating between others without one.
struct Rated(Arc<dyn StoreView>);

impl StoreView for Rated {
    fn row(&self, slot: u32) -> Option<Row<'_>> {
        self.0.row(slot)
    }

    fn location(&self, slot: u32) -> Option<Location> {
        self.0.location(slot)
    }

    fn version(&self, slot: u32) -> Option<Version> {
        self.0.version(slot)
    }

    fn details(&self, slot: u32) -> Option<Arc<ItemDetails>> {
        let rating = Some(*[1, 0, 5].get(slot as usize)?).filter(|n| *n > 0);
        Some(Arc::new(ItemDetails {
            rating,
            ..ItemDetails::default()
        }))
    }
}

#[test]
fn unknown_values_come_last_both_ways() {
    let fake = Fake::of(&["a.jpg", "b.jpg", "c.jpg", "d.jpg"]);
    let mut set = last(&fake, &request(None, FolderView::default()));
    set.store = Arc::new(Rated(set.store));
    let up = arrange(&set, &sorted_by(SortKey::Rating, false));
    assert_eq!(names(&up), ["a.jpg", "c.jpg", "b.jpg", "d.jpg"]);
    let down = arrange(&set, &sorted_by(SortKey::Rating, true));
    assert_eq!(names(&down), ["c.jpg", "a.jpg", "b.jpg", "d.jpg"]);

    // What is known about a file survives the next listing.
    let mut fake = fake;
    fake.top().push(file("e.jpg", 1, 1));
    let set = last(&fake, &request(Some(up), FolderView::default()));
    assert_eq!(set.store.details(2).unwrap().rating, Some(5));
}

fn entries() -> impl Strategy<Value = Vec<Entry>> {
    let name = "([a-cA-C]|[0-9]{1,3}|[ ._ä]){1,6}(\\.jpg|\\.PNG|\\.txt)?";
    let size = proptest::option::of(0..4u64);
    let one = (name, size, -2..3i64, any::<bool>());
    proptest::collection::vec(one, 0..60).prop_map(|all| {
        let mut entries = HashMap::new();
        for (name, size, date, is_folder) in all {
            let mut entry = if is_folder {
                folder(&name)
            } else {
                file(&name, 0, date)
            };
            entry.stat.size = size.filter(|_| !is_folder);
            entries.insert(name, entry);
        }
        entries.into_values().collect()
    })
}

fn any_sort() -> impl Strategy<Value = Sort> {
    let key = prop_oneof![
        Just(SortKey::Name),
        Just(SortKey::Modified),
        Just(SortKey::Size),
        Just(SortKey::Kind),
    ];
    (key, any::<bool>(), any::<bool>()).prop_map(|(key, descending, folders_first)| Sort {
        key,
        descending,
        folders_first,
    })
}

/// The order of two rows, written down once more in the simplest way.
fn expected(sort: Sort, a: &Row<'_>, b: &Row<'_>) -> Ordering {
    let is_file = |row: &Row<'_>| row.kind != MediaKind::Folder;
    if sort.folders_first && is_file(a) != is_file(b) {
        return is_file(a).cmp(&is_file(b));
    }
    let values = match sort.key {
        SortKey::Modified => (a.mtime_ns.map(i128::from), b.mtime_ns.map(i128::from)),
        SortKey::Size => (a.size.map(i128::from), b.size.map(i128::from)),
        _ => (None, None),
    };
    let turn = |order: Ordering| {
        if sort.descending {
            order.reverse()
        } else {
            order
        }
    };
    let by_value = match values {
        (Some(a), Some(b)) => turn(a.cmp(&b)),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    };
    let mut keys = Keys::default();
    keys.push(a.name);
    keys.push(b.name);
    let by_name = keys.get(0).cmp(keys.get(1)).then(a.name.cmp(b.name));
    let by_name = if sort.key == SortKey::Name {
        turn(by_name)
    } else {
        by_name
    };
    by_value.then(by_name)
}

proptest! {
    #[test]
    fn every_order_is_total(entries in entries(), sort in any_sort()) {
        let view = FolderView { sort, ..FolderView::default() };
        let set = last(&Fake::new(entries.clone()), &request(None, view.clone()));
        prop_assert_eq!(set.len(), entries.len());
        let rows: Vec<Row<'_>> = set.order.iter().map(|s| set.store.row(*s).unwrap()).collect();
        if sort.key != SortKey::Kind {
            for pair in rows.windows(2) {
                prop_assert_eq!(expected(sort, &pair[0], &pair[1]), Ordering::Less);
            }
        }
        // Neither the order of the folder nor the way to the result makes a difference.
        let turned: Vec<Entry> = entries.into_iter().rev().collect();
        let other = last(&Fake::new(turned), &request(None, FolderView::default()));
        prop_assert_eq!(names(&arrange(&other, &view)), names(&set));
    }

    #[test]
    fn listing_again_gives_the_same_set(before in entries(), after in entries(), sort in any_sort()) {
        let view = FolderView { sort, ..FolderView::default() };
        let first = last(&Fake::new(before), &request(None, FolderView::default()));
        let mut fake = Fake::new(after);
        fake.page = 7;
        let fresh = last(&fake, &request(None, view.clone()));
        let patched = last(&fake, &request(Some(first), view));
        let rows = |set: &SetSnapshot| -> Vec<(String, Option<u64>, Option<i64>)> {
            let rows = set.order.iter().map(|slot| set.store.row(*slot).unwrap());
            rows.map(|row| (row.name.to_owned(), row.size, row.mtime_ns)).collect()
        };
        prop_assert_eq!(rows(&patched), rows(&fresh));
    }
}
