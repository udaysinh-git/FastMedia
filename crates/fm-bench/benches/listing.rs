//! Listing and sorting 100,000 files, experiment E6 for local disks.
//!
//! Run with `cargo bench -p fm-bench --bench listing`. With `FM_BENCH_FOLDER` set to a folder that
//! one is listed, for example on a share. Otherwise 100,000 empty files are made.

use std::fs::{self, File};
use std::hint::black_box;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::channel;
use std::thread;
use std::time::{Duration, Instant};

use criterion::{BatchSize, Criterion, Throughput, criterion_group, criterion_main};
use fm_core::{
    Cancel, GridSource, ListState, Location, PlaceId, Quality, SetId, SetSnapshot, Size, Sort,
    SortKey, VPath,
};
use fm_engine::{Command, Engine, EngineConfig, Event};
use fm_testkit::corpus_bytes;
use fm_vfs::{FolderView, ListRequest, ListSource, Lister, LocalLister, arrange, known_files};

const FILES: usize = 100_000;
const SET: SetId = SetId(1);

fn at(path: impl Into<PathBuf>) -> Location {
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
                    File::create(path(first)).expect("a new file");
                    for n in first + 1..first + LINKS {
                        fs::hard_link(path(first), path(n)).expect("a new link");
                    }
                }
            });
        }
    });
}

fn request(folder: &Path, known: Option<SetSnapshot>) -> ListRequest {
    ListRequest {
        set: SET,
        source: ListSource::Folder(at(folder)),
        view: FolderView::default(),
        known,
    }
}

/// The last snapshot, and the time until the one that `is_enough`.
fn list(
    request: &ListRequest,
    is_enough: impl Fn(&SetSnapshot) -> bool,
) -> (SetSnapshot, Duration) {
    let start = Instant::now();
    let (mut last, mut time) = (None, None);
    let publish = &mut |snapshot: SetSnapshot| {
        if time.is_none() && is_enough(&snapshot) {
            time = Some(start.elapsed());
        }
        last = Some(snapshot);
    };
    let result = LocalLister.list(request, &Cancel::new(), publish);
    result.expect("a folder that can be read");
    let last = last.expect("at least one snapshot");
    (last, time.unwrap_or_else(|| start.elapsed()))
}

fn listing(c: &mut Criterion) {
    let made = tempfile::tempdir().expect("a folder for the files");
    let folder = std::env::var_os("FM_BENCH_FOLDER").map(PathBuf::from);
    let folder = folder.unwrap_or_else(|| {
        fill(made.path());
        made.path().to_owned()
    });
    let empty = request(&folder, None);
    let (set, _) = list(&empty, |_| false);

    let mut group = c.benchmark_group("listing");
    group.sample_size(20);
    group.throughput(Throughput::Elements(set.rank.len() as u64));
    let complete = |set: &SetSnapshot| matches!(set.state, ListState::Complete);
    let mut timed = |name: &str, request: &ListRequest, until: &dyn Fn(&SetSnapshot) -> bool| {
        group.bench_function(name, |b| {
            b.iter_custom(|times| (0..times).map(|_| list(request, until).1).sum());
        });
    };
    timed("first batch", &empty, &|_| true);
    timed("all names", &empty, &complete);
    timed("with sizes and dates", &empty, &|_| false);
    timed("again", &request(&folder, Some(set)), &|_| false);
    group.finish();
}

fn sorting(c: &mut Criterion) {
    let mut group = c.benchmark_group("sort");
    group.sample_size(10);
    for files in [FILES, 10 * FILES] {
        let name = |n: usize| at(format!("folder/IMG_{}.jpg", n * 7_919 % files));
        let set = known_files(SET, &(0..files).map(name).collect::<Vec<_>>());
        group.throughput(Throughput::Elements(files as u64));
        for (name, key) in [("name", SortKey::Name), ("kind", SortKey::Kind)] {
            // Files opened together are not sorted in the default order.
            let sort = Sort {
                key,
                descending: true,
                ..Sort::default()
            };
            let view = FolderView {
                sort,
                ..FolderView::default()
            };
            group.bench_function(format!("{files}/{name}"), |b| {
                b.iter(|| arrange(black_box(&set), &view));
            });
        }
    }
    group.finish();
}

/// Time until the pixels of an opened picture are there, alone and next to 100,000 others.
fn opening(c: &mut Criterion) {
    let picture = corpus_bytes("tile.jpg");
    let alone = tempfile::tempdir().expect("a folder for one file");
    let crowd = tempfile::tempdir().expect("a folder for the files");
    fill(crowd.path());
    let mut group = c.benchmark_group("open a picture");
    group.sample_size(20);
    for (name, folder, neighbours) in [("alone", &alone, 0), ("in 100,000", &crowd, FILES)] {
        let file = folder.path().join("picture.jpg");
        fs::write(&file, &picture).expect("a new file");
        let start = || {
            let (wake, woken) = channel();
            let config = EngineConfig {
                canvas: Size::new(640, 480),
                cache_bytes: Some(64 << 20),
            };
            let wake = Arc::new(move || {
                // The benchmark may have ended.
                let _ = wake.send(());
            });
            (Engine::start(config, wake), woken)
        };
        group.bench_function(name, |b| {
            b.iter_batched(
                start,
                |(engine, woken)| {
                    let files = vec![file.clone()];
                    engine.send(Command::OpenFiles { files, focus: 0 });
                    let (mut events, mut item) = (Vec::new(), None);
                    while item.is_none_or(|item| engine.view(item).quality < Some(Quality::Fit)) {
                        woken.recv().expect("the engine lives");
                        engine.drain(&mut events);
                        for event in events.drain(..) {
                            if let Event::SetOpened { focus, .. } = event {
                                item = focus;
                            }
                        }
                    }
                    (engine, woken)
                },
                BatchSize::PerIteration,
            );
        });

        // The listing comes in too.
        let (engine, woken) = start();
        let files = vec![file.clone()];
        engine.send(Command::OpenFiles { files, focus: 0 });
        let mut set = None;
        let whole = |set: Option<SetId>| {
            let set = engine.snapshot(set?)?;
            matches!(set.state, ListState::Complete).then_some(set.len())
        };
        while whole(set) != Some(neighbours + 1) {
            woken.recv().expect("the engine lives");
            let mut events = Vec::new();
            engine.drain(&mut events);
            for event in events {
                if let Event::SetOpened { set: new, .. } = event {
                    set = Some(new);
                }
            }
        }
    }
    group.finish();
}

criterion_group!(benches, listing, sorting, opening);
criterion_main!(benches);
