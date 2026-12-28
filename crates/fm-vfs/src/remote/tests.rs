use std::fs::File;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use fm_core::{EntryFlags, Seekable};

use super::*;
use crate::storage::Name;

/// One file, `/a.jpg`.
struct Fake {
    bytes: Vec<u8>,
    mtime_ns: Mutex<i64>,
    requests: Mutex<Vec<(u64, u32)>>,
    stats: AtomicU32,
    busy: AtomicBool,
}

impl Fake {
    fn new(len: usize) -> Arc<Self> {
        Arc::new(Self {
            bytes: (0..len).map(|n| (n / 7) as u8).collect(),
            mtime_ns: Mutex::new(1),
            requests: Mutex::default(),
            stats: AtomicU32::new(0),
            busy: AtomicBool::new(false),
        })
    }

    fn file(&self) -> Stat {
        Stat {
            kind: MediaKind::Image,
            size: Some(self.bytes.len() as u64),
            mtime_ns: Some(*lock(&self.mtime_ns)),
            flags: EntryFlags::empty(),
        }
    }
}

impl Remote for Fake {
    fn place(&self) -> PlaceId {
        PlaceId(7)
    }

    fn caps(&self) -> Caps {
        Caps {
            range_read: true,
            stable_mtime: true,
            stats_in_list: true,
            ..Caps::default()
        }
    }

    fn tuning(&self) -> Tuning {
        Tuning {
            reopen_cost: 512 << 10,
            max_range: 4 << 20,
        }
    }

    fn list(&self, _: &VPath, _: &Cancel) -> Result<Vec<Entry>, VfsError> {
        Ok(vec![Entry {
            name: Name::Text("a.jpg".into()),
            stat: self.file(),
        }])
    }

    fn stat(&self, _: &VPath, _: &Cancel) -> Result<Stat, VfsError> {
        self.stats.fetch_add(1, Ordering::Relaxed);
        Ok(self.file())
    }

    fn read(
        &self,
        _: &VPath,
        known: &Version,
        offset: u64,
        len: u32,
        _: &Cancel,
    ) -> Result<Bytes, VfsError> {
        if self.busy.swap(false, Ordering::Relaxed) {
            return Err(VfsErrorKind::Busy.into());
        }
        if known.mtime_ns != self.file().mtime_ns {
            return Err(VfsErrorKind::Changed.into());
        }
        lock(&self.requests).push((offset, len));
        let start = offset as usize;
        Ok(Bytes::copy_from_slice(
            &self.bytes[start..start + len as usize],
        ))
    }
}

fn path() -> VPath {
    VPath::remote("/a.jpg")
}

#[test]
fn reading_on_makes_the_requests_larger() {
    let fake = Fake::new(3 << 20);
    let storage = RemoteStorage::new(fake.clone(), None);
    let cancel = Cancel::new();
    let file = storage.open_ranged(&path(), None, &cancel).unwrap();
    let mut read = Vec::new();
    std::io::Read::read_to_end(&mut Seekable::new(&*file, &cancel), &mut read).unwrap();
    assert!(read == fake.bytes);
    let sizes: Vec<_> = lock(&fake.requests).iter().map(|r| r.1 >> 10).collect();
    assert_eq!(sizes, [64, 512, 1024, 1472]);
    let mut end = [0; 100];
    assert_eq!(file.read_at((3 << 20) - 5, &mut end, &cancel).unwrap(), 5);
    assert_eq!(lock(&fake.requests).len(), 4);
}

#[test]
fn a_kept_original_needs_no_request() {
    let folder = tempfile::tempdir().unwrap();
    let fake = Fake::new(100_000);
    let cancel = Cancel::new();
    let originals = || Some(Arc::new(Originals::new(folder.path(), 1 << 20)));
    let storage = RemoteStorage::new(fake.clone(), originals());
    let page = &mut |_| Ok(());
    let top = VPath::remote("/");
    storage
        .list(&top, ListOpts::default(), &cancel, page)
        .unwrap();
    fake.busy.store(true, Ordering::Relaxed);
    let source = storage.open(&path(), 1 << 20, &cancel).unwrap();
    assert!(source.whole().unwrap() == fake.bytes);
    assert_eq!(fake.stats.load(Ordering::Relaxed), 0);

    let storage = RemoteStorage::new(fake.clone(), originals());
    storage.open(&path(), 1 << 20, &cancel).unwrap();
    assert_eq!(lock(&fake.requests).len(), 1);

    // The version that it remembers is out of date now.
    *lock(&fake.mtime_ns) = 2;
    lock(&storage.known).insert(
        path(),
        Version {
            mtime_ns: Some(3),
            ..version(&fake.file())
        },
    );
    let source = storage.open(&path(), 1 << 20, &cancel).unwrap();
    assert_eq!(source.version().mtime_ns, Some(2));
    let error = storage.open(&path(), 10, &cancel).err().unwrap();
    assert_eq!(error.kind, VfsErrorKind::TooLarge);
}

#[test]
fn old_originals_make_room() {
    let folder = tempfile::tempdir().unwrap();
    let originals = Originals::new(folder.path(), 8_000);
    let key = |n| SourceKey([n; 16]);
    for n in 0..12 {
        originals.put(PlaceId(7), &key(n), &[n; 1_000]);
        let file = File::options()
            .write(true)
            .open(originals.path(PlaceId(7), &key(n)));
        let date = std::time::UNIX_EPOCH + Duration::from_secs(n.into());
        // Gone already when it was the oldest.
        if let Ok(file) = file {
            file.set_modified(date).unwrap();
        }
    }
    assert!(originals.get(PlaceId(7), &key(11), Some(1_000)).is_some());
    assert!(originals.get(PlaceId(7), &key(0), Some(1_000)).is_none());
    let sum: u64 = originals.files().iter().map(|file| file.1).sum();
    assert!(sum <= 8_000, "{sum}");

    // One place goes and the others stay.
    originals.put(PlaceId(8), &key(1), &[1; 500]);
    assert_eq!(originals.size_of(PlaceId(8)), 500);
    originals.forget(PlaceId(7)).unwrap();
    originals.forget(PlaceId(9)).unwrap();
    assert_eq!(originals.size_of(PlaceId(7)), 0);
    assert!(originals.get(PlaceId(8), &key(1), Some(500)).is_some());
}
