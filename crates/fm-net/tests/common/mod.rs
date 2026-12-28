//! What the tests with real servers share.
#![allow(clippy::unwrap_used)]
#![allow(dead_code)] // Each file of tests uses a part of it.

use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::path::Path;
use std::thread;
use std::time::Duration;

use fm_core::{Cancel, VPath};
use fm_vfs::{ListOpts, Storage};

const PICTURE: &str = "a.jpg";
const TIMEOUT: Duration = Duration::from_secs(60);

/// `None` where nobody has started the servers.
pub fn setting(name: &str) -> Option<String> {
    let value = env::var(name).ok();
    if value.is_none() {
        eprintln!("skipped: {name} is not set, see .github/copyparty.sh");
    }
    value
}

/// A server that does not answer fails the test instead of holding it.
pub fn limited() -> Cancel {
    let cancel = Cancel::new();
    let late = cancel.clone();
    thread::spawn(move || {
        thread::sleep(TIMEOUT);
        late.cancel();
    });
    cancel
}

pub fn check(storage: &dyn Storage, folder: &[u8]) {
    let cancel = limited();
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus");
    let there: BTreeSet<String> = fs::read_dir(&corpus)
        .unwrap()
        .map(|file| file.unwrap().file_name().into_string().unwrap())
        .filter(|name| !name.starts_with('.'))
        .collect();
    let mut found = BTreeSet::new();
    let mut size = None;
    storage
        .list(
            &VPath::remote(folder),
            ListOpts::default(),
            &cancel,
            &mut |page| {
                for entry in page.entries {
                    let name = entry.name.display().into_owned();
                    if name == PICTURE {
                        assert!(entry.stat.mtime_ns.is_some());
                        size = entry.stat.size;
                    }
                    found.insert(name);
                }
                Ok(())
            },
        )
        .unwrap();
    // copyparty leaves hidden files out unless the account may see them.
    found.retain(|name| !name.starts_with('.'));
    assert_eq!(found, there);

    let bytes = fs::read(corpus.join(PICTURE)).unwrap();
    assert_eq!(size, Some(bytes.len() as u64));
    let mut path = folder.to_vec();
    path.extend_from_slice(format!("/{PICTURE}").as_bytes());
    let path = VPath::remote(path);
    let file = storage.open_ranged(&path, None, &cancel).unwrap();
    let mut slice = [0; 1_000];
    let count = file.read_at(500, &mut slice, &cancel).unwrap();
    assert_eq!(count, slice.len());
    assert!(slice == bytes[500..1_500]);
    let whole = storage.open(&path, 1 << 30, &cancel).unwrap();
    assert!(whole.whole().unwrap() == bytes);
    // The date of a single request is the same as in the listing, which can leave out the seconds.
    let stat = storage.stat(&path, &cancel).unwrap();
    assert_eq!(stat.size, size);
    let (listed, exact) = (whole.version().mtime_ns.unwrap(), stat.mtime_ns.unwrap());
    let minute = 60_000_000_000;
    let same = listed == exact || listed == exact - exact % minute;
    assert!(same, "{listed} in the listing and {exact} alone");
}
