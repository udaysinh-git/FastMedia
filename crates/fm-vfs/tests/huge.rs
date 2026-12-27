//! A folder of 100,000 files. The exact times are measured by `fm-bench/benches/listing.rs`.

#![allow(clippy::unwrap_used)] // Clippy allows it only inside functions marked as tests.

use std::fs::{self, File};
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use fm_core::{Cancel, GridSource, ListState, Location, PlaceId, SetId, SetSnapshot, VPath};
use fm_vfs::{FolderView, ListRequest, ListSource, Lister, LocalLister, known_files};

const FILES: usize = 100_000;

/// For the best of three listings with all sizes and dates. The code of a test build is many
/// times slower than that of a release, and the runners are shared.
const LIMIT: Duration = if cfg!(debug_assertions) {
    Duration::from_secs(4)
} else {
    Duration::from_millis(1000)
};
/// The first snapshot does not wait for the rest of the folder.
const FIRST_LIMIT: Duration = Duration::from_millis(500);

fn at(path: &Path) -> Location {
    Location {
        place: PlaceId::LOCAL,
        path: VPath::local(path),
        member: None,
    }
}

/// Windows takes minutes to make so many files, so most are hard links there. NTFS allows 1024
/// links for each file. On macOS links are the slower way.
fn fill(folder: &Path) {
    const LINKS: usize = if cfg!(windows) { 1000 } else { 1 };
    let path = |n: usize| folder.join(format!("IMG_{n}.jpg"));
    thread::scope(|scope| {
        for part in 0..8 {
            scope.spawn(move || {
                for first in (0..FILES).step_by(LINKS).skip(part).step_by(8) {
                    File::create(path(first)).unwrap();
                    for n in first + 1..first + LINKS {
                        fs::hard_link(path(first), path(n)).unwrap();
                    }
                }
            });
        }
    });
}

#[test]
fn a_folder_of_100_000_files() {
    let folder = tempfile::tempdir().unwrap();
    fill(folder.path());
    let opened = folder.path().join("IMG_31415.jpg");
    let request = ListRequest {
        set: SetId(1),
        source: ListSource::Folder(at(folder.path())),
        view: FolderView {
            media_only: true,
            ..FolderView::default()
        },
        known: Some(known_files(SetId(1), &[at(&opened)])),
    };
    let mut times = Vec::new();
    for _ in 0..3 {
        let start = Instant::now();
        let mut snapshots: Vec<(Duration, SetSnapshot)> = Vec::new();
        let publish = &mut |snapshot| snapshots.push((start.elapsed(), snapshot));
        LocalLister.list(&request, &Cancel::new(), publish).unwrap();
        let total = start.elapsed();
        let (first, early) = &snapshots[0];
        assert!(early.len() < 5_000, "{} in the first one", early.len());
        assert!(matches!(early.state, ListState::Listing { .. }));
        let (_, all) = snapshots.last().unwrap();
        assert!(matches!(all.state, ListState::Complete));
        assert_eq!(all.len(), FILES);
        assert_eq!(all.order[31_415], 0, "the opened file keeps its slot");
        for (n, slot) in all.order.iter().enumerate() {
            let row = all.store.row(*slot).unwrap();
            assert_eq!(row.name, format!("IMG_{n}.jpg"));
            assert_eq!(row.size, Some(0));
        }
        times.push((total, *first));
    }
    let best = times.iter().map(|(total, _)| *total).min().unwrap();
    let first = times.iter().map(|(_, first)| *first).min().unwrap();
    assert!(best < LIMIT, "{times:?}");
    assert!(first < FIRST_LIMIT, "{times:?}");
}
