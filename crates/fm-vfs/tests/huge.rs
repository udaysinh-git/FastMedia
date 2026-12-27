//! A folder of 100,000 files. The exact times are measured by `fm-bench/benches/listing.rs`.

#![allow(clippy::unwrap_used)] // Clippy allows it only inside functions marked as tests.

use std::fs::File;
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

fn fill(folder: &Path) {
    thread::scope(|scope| {
        for part in 0..8 {
            scope.spawn(move || {
                for n in (part..FILES).step_by(8) {
                    File::create(folder.join(format!("IMG_{n}.jpg"))).unwrap();
                }
            });
        }
    });
}

#[test]
fn a_folder_of_100_000_files() {
    // The system disk of the Windows runners takes two minutes for so many files.
    let folder = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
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

#[test]
fn times_for_the_report() {
    let cargo = std::env::var_os("CARGO").unwrap();
    let folder = tempfile::tempdir().unwrap();
    let log = folder.path().join("log");
    let file = File::create(&log).unwrap();
    let mut run = std::process::Command::new(cargo)
        .args(["bench", "--locked", "-p", "fm-bench", "--bench", "listing", "--", "--quick"])
        .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .stderr(file.try_clone().unwrap())
        .stdout(file)
        .spawn()
        .unwrap();
    for _ in 0..1200 {
        if run.try_wait().unwrap().is_some() {
            break;
        }
        thread::sleep(Duration::from_secs(1));
    }
    let _ = run.kill();
    panic!("{}", std::fs::read_to_string(&log).unwrap());
}
