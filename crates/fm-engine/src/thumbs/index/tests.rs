use std::time::{Duration, Instant};

use fm_cache::PackThumbs;
use fm_core::{Demand, ListState, Nav, Size, ViewId, VisibleRange};
use fm_testkit::corpus_bytes;
use fm_testkit::uploader::HeadlessUploader;
use smallvec::{SmallVec, smallvec};

use super::*;
use crate::core::{Input, Output, Run};
use crate::fake::Files;
use crate::job::Outside;
use crate::{Command, Engine, EngineConfig, Event, OpId};

const HOST: IndexHost = IndexHost {
    power: || IndexPower::Mains,
    background: |_| {},
    may_read: |_| true,
};

const fn ms(value: u64) -> Duration {
    Duration::from_millis(value)
}

fn demand(rev: u64, set: SetId, items: std::ops::Range<usize>) -> Demand {
    Demand {
        rev,
        mode: DemandMode::Browser,
        focus: SmallVec::new(),
        canvas: Size::new(1000, 800),
        nav: Nav::default(),
        visible: smallvec![VisibleRange {
            set,
            set_rev: 0,
            items,
            bucket: ThumbBucket::Px160,
        }],
        media_playing: false,
    }
}

fn local(path: impl AsRef<Path>) -> Location {
    Location {
        place: PlaceId::LOCAL,
        path: VPath::local(path.as_ref()),
        member: None,
    }
}

struct NoDisk;

impl Outside for NoDisk {}

/// An open folder in which nothing has a thumbnail, so the screen needs nothing.
struct Sim {
    core: Core,
    run: Run,
    _cache: tempfile::TempDir,
}

impl Sim {
    fn new(scope: IndexScope) -> Self {
        let cache = tempfile::tempdir().unwrap();
        let canvas = Size::new(1000, 800);
        let mut core = Core::new(canvas, Some(1 << 20), 2, Arc::new(NoDisk));
        let command = Command::OpenFolder {
            at: local("photos/open"),
            view: FolderView::default(),
            first: None,
        };
        let store = PackThumbs::new(cache.path(), u64::MAX);
        let rules = IndexRules {
            scope,
            places: vec!["other/pinned".into()],
            ..IndexRules::default()
        };
        let opened = core.step(
            ms(0),
            [
                Input::ThumbStore(Arc::new(store)),
                Input::IndexHost(HOST),
                Input::IndexRules(rules),
                Input::Gpu(Arc::new(HeadlessUploader::new(4096, 1 << 20))),
                Input::Command(OpId(1), command),
            ],
        );
        let run = opened.lists[0].0;
        let files = Files::of(0, &["a.xyz".into(), "b.xyz".into()]);
        let listed = files.snapshot(run.set, 2, ListState::Complete);
        let demand = Box::new(demand(1, run.set, 0..2));
        let out = core.step(
            ms(0),
            [
                Input::Known(run.set, None),
                Input::Listed(run, listed),
                Input::ListEnded(run, Ok(())),
                Input::Demand(ViewId(1), demand),
            ],
        );
        assert!(out.index.is_empty(), "the user has just come");
        Self {
            core,
            run,
            _cache: cache,
        }
    }

    fn at(&mut self, now: u64, inputs: Vec<Input>) -> Output {
        self.core.step(ms(now), inputs)
    }

    fn end(&mut self, now: u64, job: &IndexJob, end: End, folders: &[&str]) -> Output {
        let done = IndexDone {
            job: job.id,
            end,
            made: 0,
            folders: folders.iter().map(local).collect(),
        };
        self.at(now, vec![Input::IndexDone(done)])
    }
}

fn only(out: Output) -> IndexJob {
    let mut jobs = out.index;
    assert_eq!(jobs.len(), 1);
    jobs.remove(0).1
}

#[test]
fn it_waits_for_rest_and_stops_when_somebody_scrolls() {
    let mut sim = Sim::new(IndexScope::Near);
    assert!(sim.at(499, Vec::new()).index.is_empty());
    let job = only(sim.at(500, Vec::new()));
    assert_eq!(job.at, local("photos/open"));

    let set = sim.run.set;
    let scrolled = Input::Demand(ViewId(1), Box::new(demand(2, set, 1..2)));
    assert!(sim.at(600, vec![scrolled]).index.is_empty());
    assert!(job.cancel.is_cancelled());
    let out = sim.end(610, &job, End::Stopped, &[]);
    assert!(out.index.is_empty());
    assert!(
        sim.core.timer().is_some_and(|timer| timer <= ms(1100)),
        "it comes back by itself"
    );
    let job = only(sim.at(1100, Vec::new()));
    assert_eq!((&job.at, job.from), (&local("photos/open"), 1));

    let mut film = demand(3, set, 1..2);
    film.media_playing = true;
    sim.at(1200, vec![Input::Demand(ViewId(1), Box::new(film))]);
    assert!(job.cancel.is_cancelled());
    sim.end(1210, &job, End::Stopped, &[]);
    assert!(sim.at(99_000, Vec::new()).index.is_empty(), "a film plays");
}

#[test]
fn the_folders_around_follow_and_then_the_places() {
    let mut sim = Sim::new(IndexScope::Places);
    let job = only(sim.at(500, Vec::new()));
    assert!(sim.end(600, &job, End::Complete, &[]).index.is_empty());
    assert!(sim.at(4999, Vec::new()).index.is_empty());
    let job = only(sim.at(5000, Vec::new()));
    assert_eq!((&job.at, job.most), (&local("photos"), 0));
    let folders = ["photos/new", "photos/open", "photos/old"];
    let mut out = sim.end(5001, &job, End::Complete, &folders);
    for expected in ["photos/new", "photos/old", "photos", "other/pinned"] {
        let job = only(out);
        assert_eq!(job.at, local(expected));
        assert!(job.most > 0);
        out = sim.end(5002, &job, End::Complete, &[]);
    }
    assert!(out.index.is_empty());
    assert_eq!(sim.core.index.report.status().rounds, 1);
    assert_eq!(sim.core.timer(), None, "nothing is left to do");

    // The hook of the watcher.
    sim.at(6000, vec![Input::FoldersChanged(vec![local("photos/new")])]);
    assert_eq!(only(sim.at(6001, Vec::new())).at, local("photos/new"));
}

#[test]
fn without_power_it_looks_again_later() {
    let mut sim = Sim::new(IndexScope::Folder);
    let job = only(sim.at(500, Vec::new()));
    assert!(sim.end(501, &job, End::Busy, &[]).index.is_empty());
    assert!(sim.at(100_000, Vec::new()).index.is_empty());
    let job = only(sim.at(120_501, Vec::new()));
    let out = sim.end(120_502, &job, End::Complete, &[]);
    assert!(out.index.is_empty(), "only the open folder");
}

#[test]
fn folders_of_a_server_have_to_be_named() {
    let at = |path: &str| Location {
        place: PlaceId(7),
        path: VPath::remote(path),
        member: None,
    };
    assert!(is_in(&at("/a/"), &at("/a/b")) && is_in(&at("/a"), &at("/a")));
    assert!(!is_in(&at("/a"), &at("/ab")) && !is_in(&at("/a"), &local("/a/b")));
    assert_eq!(above(&at("/a/b/")), Some(at("/a")));
    assert_eq!(above(&local("photos")), None);
    let sim = Sim::new(IndexScope::Near);
    assert!(sim.core.may_index(&local("photos")));
    assert!(!sim.core.may_index(&at("/a/b")));
}

/// Opens `folder` and looks at it with this host, until `is_enough`.
fn look(folder: &Path, cache: &Path, host: IndexHost, is_enough: &dyn Fn(IndexStatus) -> bool) {
    let config = EngineConfig {
        canvas: Size::new(1000, 800),
        cache_bytes: Some(64 << 20),
    };
    let engine = Engine::start(config, Arc::new(|| {}));
    engine.set_thumb_folder(cache, u64::MAX);
    engine.set_index_host(host);
    engine.set_index_rules(IndexRules::default());
    engine.gpu_ready(Arc::new(HeadlessUploader::new(4096, 1 << 30)));
    engine.send(Command::OpenFolder {
        at: local(folder),
        view: FolderView::default(),
        first: None,
    });
    let start = Instant::now();
    let mut asked = 0;
    let mut events = Vec::new();
    let mut set: Option<SetId> = None;
    while !is_enough(engine.index_status()) {
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "it takes for ever"
        );
        std::thread::sleep(ms(10));
        engine.drain(&mut events);
        for event in events.drain(..) {
            if let Event::SetOpened { set: opened, .. } = event {
                set = Some(opened);
            }
        }
        if let Some(snapshot) = set.and_then(|set| engine.snapshot(set))
            && snapshot.rev > asked
        {
            asked = snapshot.rev;
            let demand = demand(asked, snapshot.id, 0..snapshot.len());
            engine.set_demand(ViewId(1), demand);
        }
    }
    engine.shutdown(Duration::from_secs(60));
}

#[test]
fn a_folder_is_ready_before_it_is_opened() {
    let (photos, cache) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let open = photos.path().join("open");
    let write = |path: &str, from: &str| {
        let path = photos.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, corpus_bytes(from)).unwrap();
    };
    write("open/a.jpg", "a.jpg");
    write("open/inside/b.jpg", "b.jpg");
    write("beside/c.png", "c.png");
    std::fs::write(photos.path().join("beside/broken.jpg"), b"no picture").unwrap();
    look(&open, cache.path(), HOST, &|status| status.rounds > 0);

    let store = PackThumbs::new(cache.path(), u64::MAX);
    let known = |folder: &str| store.known(&local(photos.path().join(folder)));
    for (folder, name) in [("open/inside", "b.jpg"), ("beside", "c.png")] {
        let known = known(folder).unwrap();
        let thumb = known.get(name.as_bytes()).unwrap();
        assert!(thumb.has(Tier::Px160) && thumb.tiny.is_some(), "{name}");
        assert!(!thumb.has(Tier::Px320), "nobody has asked for {name}");
    }
    assert_eq!(known("beside").unwrap().len(), 1);
}

#[test]
fn on_a_battery_no_file_is_read() {
    let (photos, cache) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    std::fs::create_dir_all(photos.path().join("open/inside")).unwrap();
    let file = photos.path().join("open/inside/b.jpg");
    std::fs::write(file, corpus_bytes("b.jpg")).unwrap();
    let host = IndexHost {
        power: || IndexPower::Battery(Some(90)),
        ..HOST
    };
    let start = Instant::now();
    look(&photos.path().join("open"), cache.path(), host, &|status| {
        assert_eq!((status.made, status.rounds), (0, 0));
        start.elapsed() > Duration::from_millis(1500)
    });
    let store = PackThumbs::new(cache.path(), u64::MAX);
    assert!(
        store
            .known(&local(photos.path().join("open/inside")))
            .is_none()
    );
}
