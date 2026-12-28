use std::time::Instant;

use fm_core::{MemberPath, PlaceId};

use super::*;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

fn file(folder: &str, name: &str) -> Location {
    Location {
        place: PlaceId::LOCAL,
        path: VPath::local(Path::new(folder).join(name)),
        member: None,
    }
}

fn folder(path: &str) -> Location {
    Location {
        path: VPath::local(path),
        ..file("", "")
    }
}

fn version(n: u64) -> Version {
    Version {
        size: Some(n),
        mtime_ns: Some(1),
        etag: None,
    }
}

/// Blocks that no other thumbnail has.
fn blocks(n: u64, size: Size) -> Vec<u8> {
    let bytes = PixelFormat::Bc7.bytes(size);
    (0..bytes)
        .map(|i| (n * 31 + i * 7 + i / 16) as u8)
        .collect()
}

const SMALL: Size = Size::new(160, 107);
const LARGE: Size = Size::new(320, 213);

fn put(store: &PackThumbs, at: &Location, n: u64) {
    let (small, large) = (blocks(n, SMALL), blocks(n + 1, LARGE));
    let thumb = NewThumb {
        full_size: Size::new(6000, 4000),
        duration: n.is_multiple_of(2).then(|| Duration::from_secs(n)),
        has_alpha: false,
        average: [n as u8, 2, 3, 255],
        tiny: &[n as u8; TINY_BYTES],
        levels: &[(Tier::Px160, SMALL, &small), (Tier::Px320, LARGE, &large)],
    };
    store.put(at, &version(n), &thumb);
}

fn is_there(store: &PackThumbs, at: &Location, n: u64, tier: Tier) -> bool {
    let Some(found) = store.get(at, &version(n), tier) else {
        return false;
    };
    let (seed, size) = match tier {
        Tier::Px160 => (n, SMALL),
        _ => (n + 1, LARGE),
    };
    assert_eq!(found.size, size);
    assert_eq!(found.full_size, Size::new(6000, 4000));
    assert!(*found.blocks == *blocks(seed, size), "another picture");
    true
}

/// The store cleans up on a thread of its own.
fn wait(store: &PackThumbs) {
    let start = Instant::now();
    while store.shared.is_busy.load(Ordering::Acquire) {
        assert!(start.elapsed() < Duration::from_secs(60), "still busy");
        thread::sleep(Duration::from_millis(1));
    }
}

/// Ends the store with its thread, so that the next one may write.
fn close(store: PackThumbs) {
    let start = Instant::now();
    while Arc::strong_count(&store.shared) > 1 {
        assert!(start.elapsed() < Duration::from_secs(60), "still busy");
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn thumbnails_come_back_with_their_shape() {
    let root = tempfile::tempdir().unwrap();
    let store = PackThumbs::new(root.path(), u64::MAX);
    let a = file("/pictures", "a.jpg");
    assert!(store.known(&folder("/pictures")).is_none());
    assert!(!is_there(&store, &a, 4, Tier::Px160));
    put(&store, &a, 4);
    put(&store, &file("/pictures", "b.jpg"), 5);
    assert!(is_there(&store, &a, 4, Tier::Px160));
    close(store);

    let store = PackThumbs::new(root.path(), u64::MAX);
    assert!(is_there(&store, &a, 4, Tier::Px320));
    assert!(!is_there(&store, &a, 4, Tier::Px640));
    assert!(!is_there(&store, &a, 3, Tier::Px320), "another version");
    // With the separator at the end that some paths have.
    let known = store.known(&folder("/pictures/")).unwrap();
    assert_eq!(known.len(), 2);
    let b = known.get(b"b.jpg").unwrap();
    assert!(b.is_for(&version(5)) && !b.is_for(&version(4)));
    assert_eq!((b.full_size, b.duration), (Size::new(6000, 4000), None));
    assert_eq!(b.tiny, Some(&[5; TINY_BYTES][..]));
    let known_a = known.get(b"a.jpg").unwrap();
    assert_eq!(known_a.duration, Some(Duration::from_secs(4)));

    // A changed file replaces the old one, and pages of an archive are files of a folder.
    put(&store, &a, 6);
    assert!(is_there(&store, &a, 6, Tier::Px160) && !is_there(&store, &a, 4, Tier::Px160));
    let page = Location {
        member: Some(MemberPath(Arc::from(&b"p/1.png"[..]))),
        ..file("/pictures", "comic.cbz")
    };
    put(&store, &page, 7);
    let known = store.known(&folder("/pictures/comic.cbz")).unwrap();
    assert!(known.get(b"p/1.png").is_some());
}

#[test]
fn a_later_put_adds_a_tier() {
    let root = tempfile::tempdir().unwrap();
    let store = PackThumbs::new(root.path(), u64::MAX);
    let a = file("/pictures", "a.jpg");
    let size = Size::new(640, 427);
    let blocks = blocks(9, size);
    let thumb = NewThumb {
        full_size: Size::new(6000, 4000),
        duration: None,
        has_alpha: true,
        average: [0; 4],
        tiny: &[1; TINY_BYTES],
        levels: &[(Tier::Px640, size, &blocks)],
    };
    put(&store, &a, 1);
    store.put(&a, &version(1), &thumb);
    assert!(is_there(&store, &a, 1, Tier::Px320));
    let found = store.get(&a, &version(1), Tier::Px640).unwrap();
    assert!(*found.blocks == *blocks);
    // The wrong number of bytes would show garbage.
    let wrong = [(Tier::Px640, size, &blocks[16..])];
    let wrong = NewThumb {
        levels: &wrong,
        ..thumb
    };
    store.put(&a, &version(2), &wrong);
    assert!(store.get(&a, &version(2), Tier::Px640).is_none());
}

#[test]
fn a_screen_is_three_opens_and_no_work() {
    let root = tempfile::tempdir().unwrap();
    let store = PackThumbs::new(root.path(), u64::MAX);
    let at = |n: u64| file("/pictures", &format!("{n:04}.jpg"));
    for n in 0..200 {
        put(&store, &at(n), n);
    }
    close(store);

    let mut report = String::new();
    for tier in [Tier::Px160, Tier::Px320] {
        let store = PackThumbs::new(root.path(), u64::MAX);
        assert!(store.shared.disk().is_some());
        let before = store.disk_work().opens;
        let start = Instant::now();
        let known = store.known(&folder("/pictures")).unwrap();
        let tiny = known.iter().filter(|(_, thumb)| thumb.tiny.is_some());
        assert_eq!(tiny.count(), 200);
        let opened = start.elapsed();
        // From the middle outwards, as the scheduler asks.
        let mut order: Vec<u64> = (60..114).collect();
        order.sort_by_key(|n| n.abs_diff(87));
        let found: Vec<_> = order
            .iter()
            .filter_map(|n| store.get(&at(*n), &version(*n), tier))
            .collect();
        let took = start.elapsed();
        assert_eq!(found.len(), 54);
        let work = store.disk_work();
        let opens = work.opens - before;
        assert_eq!(opens, 3, "the index, the tiny pictures and one tier");
        assert!(work.reads <= 2 + 5, "{work:?}");
        report += &format!(
            "store, 54 of {}: index and tiny {opened:?}, all {took:?}, {opens} opens, {} reads, {} KB\n",
            tier.edge(),
            work.reads,
            work.bytes / 1024
        );
    }
    let gallery = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/gallery");
    fs::create_dir_all(&gallery).unwrap();
    fs::write(gallery.join("thumb-store.txt"), report).unwrap();
}

fn only_pack(root: &Path) -> PathBuf {
    let mut packs = children(root).flat_map(|(path, _)| children(&path));
    let (pack, _) = packs.next().unwrap();
    assert!(packs.next().is_none());
    pack
}

#[test]
fn interrupted_writes_cost_only_themselves() {
    let root = tempfile::tempdir().unwrap();
    let at = |n: u64| file("/pictures", &format!("{n:04}.jpg"));
    let (mut length, mut state) = (0, 0x2545_f491_4f6c_dd1d_u64);
    let mut random = |most: u64| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state % most.max(1)
    };
    let mut torn = 0;
    for n in 0..1000 {
        let store = PackThumbs::new(root.path(), u64::MAX);
        put(&store, &at(n % 100), n);
        assert!(is_there(&store, &at(n % 100), n, Tier::Px160));
        close(store);
        let index = only_pack(root.path()).join(INDEX);
        let now = fs::metadata(&index).unwrap().len();
        // Every other write stops anywhere in the record, or leaves noise.
        if n % 2 == 1 {
            let mut file = OpenOptions::new().write(true).open(&index).unwrap();
            file.set_len(length + random(now - length)).unwrap();
            if n % 4 == 1 {
                file.seek(SeekFrom::End(0)).unwrap();
                file.write_all(&vec![random(256) as u8; random(300) as usize])
                    .unwrap();
            }
            torn += 1;
        }
        length = fs::metadata(&index).unwrap().len();
    }
    assert_eq!(torn, 500);
    // The last whole write of each name was an even one.
    let store = PackThumbs::new(root.path(), u64::MAX);
    for n in (900..1000).step_by(2) {
        assert!(is_there(&store, &at(n % 100), n, Tier::Px160), "{n}");
        assert!(is_there(&store, &at(n % 100), n, Tier::Px320), "{n}");
    }
}

#[test]
fn a_damaged_picture_is_never_shown() {
    let root = tempfile::tempdir().unwrap();
    let a = file("/pictures", "a.jpg");
    let store = PackThumbs::new(root.path(), u64::MAX);
    put(&store, &a, 1);
    close(store);
    let level = only_pack(root.path()).join("160");
    let mut bytes = fs::read(&level).unwrap();
    bytes[5000] ^= 4;
    fs::write(&level, &bytes).unwrap();
    let store = PackThumbs::new(root.path(), u64::MAX);
    assert!(!is_there(&store, &a, 1, Tier::Px160));
    assert!(is_there(&store, &a, 1, Tier::Px320));
    // It is made again.
    put(&store, &a, 1);
    assert!(is_there(&store, &a, 1, Tier::Px160));
}

#[test]
fn two_processes_write_and_see_each_other() {
    let root = tempfile::tempdir().unwrap();
    let at = |n: u64| file("/pictures", &format!("{n}.jpg"));
    let first = PackThumbs::new(root.path(), u64::MAX);
    put(&first, &at(1), 1);
    wait(&first);
    // The lock belongs to the open file, so a second store behaves like a second process.
    let second = PackThumbs::new(root.path(), u64::MAX);
    assert!(is_there(&second, &at(1), 1, Tier::Px160));
    for n in 2..20 {
        put(if n % 2 == 0 { &second } else { &first }, &at(n), n);
    }
    for store in [&first, &second] {
        for n in 1..20 {
            assert!(is_there(store, &at(n), n, Tier::Px160), "{n}");
            assert!(is_there(store, &at(n), n, Tier::Px320), "{n}");
        }
        assert_eq!(store.known(&folder("/pictures")).unwrap().len(), 19);
    }
    // Room made by one is seen by the other, which writes into the new file.
    let shared = &first.shared;
    let dir = shared.pack(&folder("/pictures")).dir.clone();
    lock(&shared.pack(&folder("/pictures")).folder).drop_level(&dir, Tier::Px320);
    put(&second, &at(30), 30);
    for store in [&first, &second] {
        assert!(is_there(store, &at(30), 30, Tier::Px320));
    }
    close(first);
    close(second);
    let store = PackThumbs::new(root.path(), u64::MAX);
    assert!(is_there(&store, &at(30), 30, Tier::Px320));
}

#[test]
fn a_process_that_hangs_does_not_stop_the_other() {
    let root = tempfile::tempdir().unwrap();
    let a = file("/pictures", "a.jpg");
    let store = PackThumbs::new(root.path(), u64::MAX);
    put(&store, &a, 1);
    let used = OpenOptions::new()
        .write(true)
        .open(root.path().join("used"))
        .unwrap();
    used.lock().unwrap();
    let start = Instant::now();
    for n in 2..200 {
        put(&store, &a, n);
    }
    assert!(start.elapsed() < Duration::from_secs(10));
    assert!(is_there(&store, &a, 1, Tier::Px160), "it still reads");
}

#[test]
fn files_that_are_gone_lose_their_thumbnails() {
    let (root, pictures) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let path = pictures.path();
    let at = |name: &str| Location {
        place: PlaceId::LOCAL,
        path: VPath::local(path.join(name)),
        member: None,
    };
    fs::write(path.join("stays.jpg"), "").unwrap();
    let store = PackThumbs::new(root.path(), u64::MAX);
    // A folder with thumbnails of its own.
    for (n, name) in (0..).zip(["stays.jpg", "gone.jpg", "sub", "sub/a.jpg"]) {
        put(&store, &at(name), n);
    }
    wait(&store);
    let sub = store.shared.place(&tidy(&at("sub"))).1;
    assert!(sub.is_dir());
    let folder = Location {
        path: VPath::local(path),
        ..at("")
    };
    store.tidy(&folder);
    wait(&store);
    let known = store.known(&folder).unwrap();
    assert_eq!(known.len(), 1);
    assert!(known.get(b"stays.jpg").is_some());
    assert!(!sub.exists());
    // A disk that was pulled out keeps its thumbnails.
    let away = file("/not/there", "a.jpg");
    put(&store, &away, 5);
    store.tidy(&split(&away).0);
    assert!(is_there(&store, &away, 5, Tier::Px160));
}

#[test]
fn nothing_is_kept_too() {
    let root = tempfile::tempdir().unwrap();
    let song = file("/songs", "a.mp3");
    let store = PackThumbs::new(root.path(), u64::MAX);
    assert!(!store.has_nothing(&song, &version(1)));
    store.put_nothing(&song, &version(1));
    close(store);
    let store = PackThumbs::new(root.path(), u64::MAX);
    assert!(store.has_nothing(&song, &version(1)));
    assert!(!store.has_nothing(&song, &version(2)), "it has changed");
    put(&store, &song, 2);
    assert!(!store.has_nothing(&song, &version(2)));
    assert!(is_there(&store, &song, 2, Tier::Px160));
}

#[test]
fn a_smaller_limit_counts_at_once() {
    let root = tempfile::tempdir().unwrap();
    let each = PixelFormat::Bc7.bytes(SMALL) + PixelFormat::Bc7.bytes(LARGE);
    let store = PackThumbs::new(root.path(), u64::MAX);
    for n in 0..9 {
        put(&store, &file("/a", &format!("{n}.jpg")), n);
    }
    wait(&store);
    store.set_limit(3 * each);
    wait(&store);
    assert!(store.shared.total.load(Ordering::Relaxed) <= 3 * each);
}

#[test]
fn the_oldest_folders_give_way_and_the_largest_tier_first() {
    let root = tempfile::tempdir().unwrap();
    let one = PixelFormat::Bc7.bytes(SMALL) + PixelFormat::Bc7.bytes(LARGE);
    let folders = ["/a", "/b", "/c"];
    let store = PackThumbs::new(root.path(), u64::MAX);
    for (n, path) in (0..).zip(folders) {
        put(&store, &file(path, "1.jpg"), n);
        put(&store, &file(path, "2.jpg"), n);
    }
    let dirs = folders.map(|path| store.shared.pack(&tidy(&folder(path))).dir.clone());
    close(store);
    // The dates of files written in a row can be equal.
    for (days, dir) in [30, 20, 0].into_iter().zip(&dirs) {
        let index = OpenOptions::new().write(true).open(dir.join(INDEX));
        let date = SystemTime::now() - DAY * days;
        index.unwrap().set_modified(date).unwrap();
    }
    // Room for less than the three folders and one more thumbnail.
    let limit = one * 6 + 60_000;
    let store = PackThumbs::new(root.path(), limit);
    put(&store, &file("/c", "3.jpg"), 2);
    wait(&store);
    let there = |path: &str, n, tier| is_there(&store, &file(path, "1.jpg"), n, tier);
    assert!(!there("/a", 0, Tier::Px320), "the oldest");
    assert!(there("/a", 0, Tier::Px160));
    assert!(there("/b", 1, Tier::Px320) && there("/c", 2, Tier::Px320));
    assert!(store.shared.total.load(Ordering::Relaxed) <= limit);
    let files: u64 = dirs
        .iter()
        .flat_map(|dir| children(dir))
        .map(|(_, about)| about.len())
        .sum();
    assert_eq!(files, store.shared.total.load(Ordering::Relaxed));
}

#[test]
fn the_last_fifth_is_not_for_guesses() {
    let root = tempfile::tempdir().unwrap();
    let each = PixelFormat::Bc7.bytes(SMALL) + PixelFormat::Bc7.bytes(LARGE);
    let store = PackThumbs::new(root.path(), 10 * each);
    assert!(store.has_room());
    for n in 0..9 {
        put(&store, &file("/a", &format!("{n}.jpg")), n);
    }
    assert!(!store.has_room());
}

#[test]
fn the_limit_counts_files_that_are_open() {
    let root = tempfile::tempdir().unwrap();
    let limit = 3 * (PixelFormat::Bc7.bytes(SMALL) + PixelFormat::Bc7.bytes(LARGE));
    let store = PackThumbs::new(root.path(), limit);
    // The folder on screen: its files stay open all the time.
    for n in 0..12 {
        put(&store, &file("/a", &format!("{n}.jpg")), n);
        wait(&store);
    }
    let files = fs::read_dir(only_pack(root.path())).unwrap();
    // Asked by path, since a listing can have an old size on Windows.
    let sizes = files.map(|file| fs::metadata(file.unwrap().path()).unwrap().len());
    let size: u64 = sizes.sum();
    assert!(size <= limit, "{size} bytes with a limit of {limit}");
    assert_eq!(size, store.shared.total.load(Ordering::Relaxed));
}

#[test]
fn what_was_replaced_is_cleaned_up() {
    let root = tempfile::tempdir().unwrap();
    let at = |n: u64| file("/pictures", &format!("{n:02}.jpg"));
    let store = PackThumbs::new(root.path(), u64::MAX);
    for round in 0..4 {
        for n in 0..40 {
            put(&store, &at(n), round * 40 + n);
        }
    }
    let pack = only_pack(root.path());
    let size = || fs::metadata(pack.join("320")).map_or(0, |about| about.len());
    let before = size();
    wait(&store);
    store.known(&folder("/pictures")).unwrap();
    wait(&store);
    assert_eq!(size(), 0, "the file has another name now");
    let now = fs::metadata(pack.join("320-1")).unwrap().len();
    assert_eq!(now * 4, before);
    for n in 0..40 {
        assert!(is_there(&store, &at(n), 120 + n, Tier::Px320));
    }
    put(&store, &at(50), 50);
    close(store);
    let store = PackThumbs::new(root.path(), u64::MAX);
    assert!(is_there(&store, &at(50), 50, Tier::Px160));
    assert_eq!(store.known(&folder("/pictures")).unwrap().len(), 41);
}

#[test]
fn the_files_of_the_old_store_go() {
    let root = tempfile::tempdir().unwrap();
    let old = root.path().join("3f");
    fs::create_dir(&old).unwrap();
    fs::write(old.join("3f00-320"), [0; 100]).unwrap();
    let store = PackThumbs::new(root.path(), u64::MAX);
    put(&store, &file("/pictures", "a.jpg"), 1);
    wait(&store);
    assert!(!old.join("3f00-320").exists());
    assert!(is_there(
        &store,
        &file("/pictures", "a.jpg"),
        1,
        Tier::Px160
    ));
}

#[test]
fn a_large_folder_opens_quickly() {
    let root = tempfile::tempdir().unwrap();
    let store = PackThumbs::new(root.path(), u64::MAX);
    put(&store, &file("/pictures", "a.jpg"), 1);
    close(store);
    let pack = only_pack(root.path());
    let mut index = index::head(0, b"/pictures");
    let tiny = vec![1; 10_000 * TINY_BYTES];
    for n in 0..10_000_u32 {
        let record = Record {
            tiny: Some((n, sum(&tiny[..TINY_BYTES]))),
            ..Record::default()
        };
        index.extend(record.encode(format!("IMG_{n:05}.jpg").as_bytes()).unwrap());
    }
    fs::write(pack.join(INDEX), index).unwrap();
    fs::write(pack.join("tiny"), tiny).unwrap();
    let fastest = (0..5).map(|_| {
        let store = PackThumbs::new(root.path(), u64::MAX);
        let start = Instant::now();
        let known = store.known(&folder("/pictures")).unwrap();
        assert_eq!(known.len(), 10_000);
        assert!(known.get(b"IMG_09999.jpg").unwrap().tiny.is_some());
        start.elapsed()
    });
    let fastest = fastest.min().unwrap();
    // The goal is 5 ms. A shared machine gets more room.
    assert!(fastest < Duration::from_millis(100), "{fastest:?}");
    let gallery = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/gallery");
    fs::create_dir_all(&gallery).unwrap();
    let text = format!("index and tiny pictures of 10,000 files: {fastest:?}\n");
    fs::write(gallery.join("thumb-index.txt"), text).unwrap();
}

#[test]
fn a_disk_with_another_letter_keeps_its_thumbnails() {
    // The test names its disks, and all others stay fixed ones.
    fm_core::set_volumes(|path| {
        let root = path.ancestors().find(|folder| {
            let name = folder.file_name().unwrap_or_default().to_string_lossy();
            name.starts_with("stick-")
        });
        root.map_or(Volume::Fixed, |root| Volume::Removable {
            id: "1a2b".into(),
            root: root.to_owned(),
        })
    });
    let root = tempfile::tempdir().unwrap();
    let store = PackThumbs::new(root.path(), u64::MAX);
    put(&store, &file("/stick-e/2024", "a.jpg"), 4);
    let moved = file("/stick-f/2024", "a.jpg");
    assert!(is_there(&store, &moved, 4, Tier::Px160));
    assert!(store.known(&folder("/stick-f/2024")).is_some());
    let other = file("/disk/2024", "a.jpg");
    assert!(!is_there(&store, &other, 4, Tier::Px160));
}
