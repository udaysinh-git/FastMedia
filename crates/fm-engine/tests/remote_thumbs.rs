//! How long the grid waits for a real copyparty that is far away. `.github/thumbs.sh` starts the
//! server, and a proxy adds the distance. The numbers go to the log and to section "Measured" of
//! `docs/research/13-fast-thumbnails-remote.md`.
#![cfg(feature = "copyparty")]
#![allow(clippy::unwrap_used)] // Clippy spares only the test functions themselves.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use fm_config::{FolderThumbs, RemoteUrl};
use fm_core::trace::{self, Stage};
use fm_core::{
    Demand, DemandMode, GridSource, ItemId, Nav, SetId, SetSnapshot, Size, ThumbBucket, Trust,
    ViewId, VisibleRange,
};
use fm_engine::{Command, Engine, EngineConfig, Event, FolderView, ThumbState};
use fm_testkit::uploader::HeadlessUploader;
use fm_testkit::{SlowProxy, Traffic};
use smallvec::{SmallVec, smallvec};

const LIMIT: Duration = Duration::from_secs(60);
const COLUMNS: usize = 8;
const CELLS: usize = 60;

/// The port of the server. `None` where nobody has started it.
fn server() -> Option<u16> {
    let Ok(url) = std::env::var("FM_TEST_THUMBS") else {
        eprintln!("skipped: FM_TEST_THUMBS is not set, see .github/thumbs.sh");
        return None;
    };
    Some(RemoteUrl::parse(&url).unwrap().connection.port)
}

fn ms(milliseconds: u64) -> Duration {
    Duration::from_millis(milliseconds)
}

/// One window with a grid.
struct Grid {
    engine: Engine,
    woken: Receiver<()>,
    opened: Option<SetId>,
    snapshot: Option<SetSnapshot>,
    rev: u64,
    start: Instant,
}

impl Grid {
    /// With nothing kept from an earlier run, unless `data` has something.
    fn open(url: String, data: &Path) -> Self {
        Self::log_in(url, data, None)
    }

    fn log_in(url: String, data: &Path, password: Option<String>) -> Self {
        let (wake, woken) = channel();
        let config = EngineConfig {
            canvas: Size::new(1920, 1080),
            cache_bytes: Some(64 << 20),
        };
        let wake = move || {
            // The test may have ended.
            let _ = wake.send(());
        };
        let engine = Engine::start(config, Arc::new(wake));
        engine.set_data_dir(Some(data.to_owned()));
        engine.set_thumb_folder(data.join("thumbs"), 64 << 20);
        engine.set_folder_thumbs(FolderThumbs::Composed, false);
        engine.gpu_ready(Arc::new(HeadlessUploader::new(4096, 1 << 30)));
        if let Some(password) = password {
            let servers = engine.servers();
            servers.set_trust_prompt(Arc::new(|_| Trust::Once));
            servers.set_password(&RemoteUrl::parse(&url).unwrap().connection, password);
        }
        let view = FolderView::default();
        let start = Instant::now();
        engine.send(Command::OpenUrl {
            url,
            view,
            first: None,
        });
        Self {
            engine,
            woken,
            opened: None,
            snapshot: None,
            rev: 0,
            start,
        }
    }

    /// Another folder over the same connection.
    #[cfg(feature = "sftp")]
    fn go(&mut self, url: String) {
        (self.opened, self.snapshot) = (None, None);
        self.start = Instant::now();
        let view = FolderView::default();
        self.engine.send(Command::OpenUrl {
            url,
            view,
            first: None,
        });
    }

    /// Looks at the rows until `is_done` says so, and gives the time since the folder was opened.
    fn wait(
        &mut self,
        rows: std::ops::Range<usize>,
        is_done: impl Fn(&[ThumbState]) -> bool,
    ) -> Duration {
        let mut events = Vec::new();
        let mut demanded = None;
        let end = Instant::now() + LIMIT;
        loop {
            self.engine.drain(&mut events);
            for event in events.drain(..) {
                match event {
                    Event::SetOpened { set, .. } => {
                        self.opened = Some(set);
                        self.snapshot = self.engine.snapshot(set).map(|s| (*s).clone());
                    }
                    Event::SetChanged { set, .. } if self.opened == Some(set) => {
                        self.snapshot = self.engine.snapshot(set).map(|s| (*s).clone());
                    }
                    Event::OpenFailed { error, .. } => panic!("{error}"),
                    _ => {}
                }
            }
            if let Some(snapshot) = self.snapshot.as_ref().filter(|s| s.len() > 0) {
                let end = rows.end.min(snapshot.len());
                let items = rows.start.min(end)..end;
                if demanded != Some(snapshot.rev) {
                    demanded = Some(snapshot.rev);
                    self.rev += 1;
                    let demand = demand(self.rev, snapshot, items.clone());
                    self.engine.set_demand(ViewId(1), demand);
                }
                let states: Vec<ThumbState> = items
                    .map(|at| self.state(snapshot.item_at(at).unwrap()))
                    .collect();
                if is_done(&states) {
                    return self.start.elapsed();
                }
            }
            let left = end.saturating_duration_since(Instant::now());
            self.woken.recv_timeout(left).expect("too late");
        }
    }

    fn state(&self, item: ItemId) -> ThumbState {
        self.engine.thumb(item, ThumbBucket::Px320)
    }

    fn names(&self, which: impl Fn(&ThumbState) -> bool) -> Vec<String> {
        let snapshot = self.snapshot.as_ref().unwrap();
        let items = (0..snapshot.len()).filter_map(|at| snapshot.item_at(at));
        items
            .filter(|item| which(&self.state(*item)))
            .map(|item| snapshot.row(item).unwrap().name.to_owned())
            .collect()
    }
}

impl Drop for Grid {
    fn drop(&mut self) {
        self.engine.shutdown(Duration::from_secs(20));
    }
}

fn demand(rev: u64, snapshot: &SetSnapshot, items: std::ops::Range<usize>) -> Demand {
    Demand {
        rev,
        mode: DemandMode::Browser,
        focus: SmallVec::new(),
        canvas: Size::new(1920, 1080),
        nav: Nav::default(),
        visible: smallvec![VisibleRange {
            set: snapshot.id,
            set_rev: snapshot.rev,
            items,
            bucket: ThumbBucket::Px320,
        }],
        media_playing: false,
    }
}

fn is_there(state: &ThumbState) -> bool {
    matches!(state, ThumbState::Ready(_))
}

fn all_there(states: &[ThumbState]) -> bool {
    states.len() == CELLS && states.iter().all(is_there)
}

fn a_row_is_there(states: &[ThumbState]) -> bool {
    let (rows, _) = states.as_chunks::<COLUMNS>();
    rows.iter().any(|row| row.iter().all(is_there))
}

struct Run {
    steps: BTreeMap<Stage, (usize, Duration)>,
    row: Duration,
    screen: Duration,
    traffic: Traffic,
}

fn fill(server: u16, folder: &str, round_trip: Duration) -> Run {
    let proxy = SlowProxy::new(server, round_trip).unwrap();
    let data = tempfile::tempdir().unwrap();
    let url = format!("copyparty://127.0.0.1:{}/{folder}/", proxy.port());
    trace::set_on(true);
    let mut grid = Grid::open(url, data.path());
    let row = grid.wait(0..CELLS, a_row_is_there);
    let screen = grid.wait(0..CELLS, all_there);
    let traffic = proxy.traffic();
    trace::set_on(false);
    let mut steps = BTreeMap::<Stage, (usize, Duration)>::new();
    for event in trace::take() {
        let step = steps.entry(event.stage).or_default();
        *step = (step.0 + 1, step.1 + event.own);
    }
    Run {
        steps,
        row,
        screen,
        traffic,
    }
}

/// Requests for the files themselves instead of their thumbnails.
fn originals(traffic: &Traffic) -> Vec<&String> {
    let requests = traffic.requests.iter();
    let is_original =
        |r: &&String| !r.contains("?th=") && !r.contains("?ls") && !r.contains("?zip");
    requests.filter(is_original).collect()
}

fn median(mut times: Vec<Duration>) -> Duration {
    times.sort_unstable();
    times[times.len() / 2]
}

#[test]
fn a_screen_of_photos_arrives_in_time() {
    let Some(server) = server() else {
        return;
    };
    // The targets of section 7 for a server that has the thumbnails.
    for (round_trip, row, screen) in [(1, 80, 250), (30, 200, 400), (100, 500, 1_000)] {
        let runs: Vec<Run> = (0..5)
            .map(|_| fill(server, "shots", ms(round_trip)))
            .collect();
        let first = median(runs.iter().map(|run| run.row).collect());
        let all = median(runs.iter().map(|run| run.screen).collect());
        if round_trip == 1 {
            eprintln!("Steps of the last run, times of all threads:");
            for (stage, (count, own)) in &runs[4].steps {
                eprintln!("  {stage:?}: {count} times, {} ms", own.as_millis());
            }
        }
        let last = &runs[4].traffic;
        eprintln!(
            "MEASURED copyparty with thumbnails, {round_trip} ms: first row {} ms (target {row}), \
             60 thumbnails {} ms (target {screen}), {} requests, {} connections, {} KB",
            first.as_millis(),
            all.as_millis(),
            last.requests.len(),
            last.connections,
            last.bytes >> 10,
        );
        for run in &runs {
            assert_eq!(originals(&run.traffic), Vec::<&String>::new());
            assert!(run.traffic.most_connections <= 26, "{:?}", run.traffic);
        }
        // Runners are shared and slow at times, and most of the program is not optimized here.
        assert!(all < ms(3_000) + 3 * ms(screen), "{all:?}");
    }
}

#[test]
fn a_server_that_has_to_make_them_is_asked_for_the_screen_first() {
    let Some(server) = server() else {
        return;
    };
    let run = fill(server, "cold", ms(30));
    eprintln!(
        "MEASURED copyparty without thumbnails yet, 30 ms: first row {} ms, 60 thumbnails {} ms",
        run.row.as_millis(),
        run.screen.as_millis(),
    );
    assert_eq!(originals(&run.traffic), Vec::<&String>::new());
}

#[test]
fn films_songs_and_folders_on_a_server_have_thumbnails() {
    let Some(server) = server() else {
        return;
    };
    let show = |folder: &str| {
        let proxy = SlowProxy::new(server, ms(1)).unwrap();
        let data = tempfile::tempdir().unwrap();
        let url = format!("copyparty://127.0.0.1:{}/{folder}/", proxy.port());
        let mut grid = Grid::open(url, data.path());
        grid.wait(0..CELLS, |states| !states.contains(&ThumbState::Pending));
        (grid.names(is_there), proxy.traffic())
    };
    let (with, _) = show("mixed");
    for name in [
        "album",
        "clip.mp4",
        "song.mp3",
        "a.jpg",
        "a.png",
        "tiles.tif",
    ] {
        assert!(
            with.iter().any(|n| n == name),
            "{name} is missing in {with:?}"
        );
    }
    assert!(!with.iter().any(|n| n == "empty" || n == "broken.jpg"));

    // Small pictures come whole from a server without thumbnails, and films never do.
    let (without, traffic) = show("plain");
    assert!(without.iter().any(|name| name == "a.jpg"), "{without:?}");
    let film = |request: &&String| request.contains(".mp4") && !request.contains("?th=");
    assert_eq!(traffic.requests.iter().find(film), None);
    assert!(traffic.bytes < 20 << 20, "{} bytes", traffic.bytes);
}

#[test]
fn later_screens_come_many_at_a_time_before_anybody_looks() {
    let Some(server) = server() else {
        return;
    };
    let proxy = SlowProxy::new(server, ms(100)).unwrap();
    let data = tempfile::tempdir().unwrap();
    let url = format!("copyparty://127.0.0.1:{}/shots/", proxy.port());
    let mut grid = Grid::open(url, data.path());
    grid.wait(0..CELLS, all_there);
    // Until nothing more arrives.
    let end = Instant::now() + LIMIT;
    let (mut before, mut quiet) = (proxy.traffic(), 0);
    loop {
        std::thread::sleep(ms(500));
        let now = proxy.traffic();
        let has_asked = now.requests.iter().any(|r| r.contains("?zip"));
        quiet = if has_asked && now.bytes == before.bytes {
            quiet + 1
        } else {
            0
        };
        if quiet == 5 {
            break;
        }
        assert!(Instant::now() < end, "{now:?}");
        before = now;
    }
    let single = |traffic: &Traffic| {
        let requests = traffic.requests.iter();
        requests.filter(|r| r.contains("?th=")).count()
    };
    let asked = single(&before);
    let start = Instant::now();
    grid.wait(120..120 + CELLS, all_there);
    eprintln!(
        "MEASURED scrolling two screens on, 100 ms: 60 thumbnails after {} ms",
        start.elapsed().as_millis(),
    );
    assert_eq!(single(&proxy.traffic()), asked);
}

#[test]
fn scrolling_far_opens_few_connections() {
    let Some(server) = server() else {
        return;
    };
    let proxy = SlowProxy::new(server, ms(30)).unwrap();
    let data = tempfile::tempdir().unwrap();
    let url = format!("copyparty://127.0.0.1:{}/shots/", proxy.port());
    let mut grid = Grid::open(url, data.path());
    grid.wait(0..20, |states| states.iter().any(is_there));
    for start in (20..180).step_by(10) {
        grid.wait(start..start + 20, |_| true);
        std::thread::sleep(ms(40));
    }
    grid.wait(180..200, |states| states.iter().all(is_there));
    let traffic = proxy.traffic();
    eprintln!(
        "MEASURED scrolling through 200 photos: {} requests, {} connections, {} at once",
        traffic.requests.len(),
        traffic.connections,
        traffic.most_connections,
    );
    assert!(traffic.most_connections <= 26, "{traffic:?}");
    assert_eq!(originals(&traffic), Vec::<&String>::new());
}

/// The SFTP server of `.github/servers.sh` behind a proxy, with one of the folders of `thumbs.sh`.
#[cfg(feature = "sftp")]
fn over_sftp(folder: &str, round_trip: u64) -> Option<(SlowProxy, tempfile::TempDir, Grid)> {
    let first = "FM_TEST_SFTP_FOLDER";
    let setting = |name| std::env::var(name).ok();
    let (Some(url), Some(password), Some(first), Some(folder)) = (
        setting("FM_TEST_SFTP"),
        setting("FM_TEST_SFTP_PASSWORD"),
        setting(first),
        setting(folder),
    ) else {
        eprintln!("skipped: {folder} is not set, see .github/thumbs.sh");
        return None;
    };
    let connection = RemoteUrl::parse(&url).unwrap().connection;
    let proxy = SlowProxy::new(connection.port, ms(round_trip)).unwrap();
    let data = tempfile::tempdir().unwrap();
    let url = |folder: &str| {
        let (user, port) = (&connection.user, proxy.port());
        format!("sftp://{user}@127.0.0.1:{port}{folder}/")
    };
    // The login takes 10 round trips or so, once.
    let mut grid = Grid::log_in(url(&first), data.path(), Some(password));
    grid.wait(0..1, |states| states.len() == 1);
    eprintln!(
        "MEASURED SFTP with new connection, {round_trip} ms: a small folder after {} ms",
        grid.start.elapsed().as_millis(),
    );
    grid.go(url(&folder));
    Some((proxy, data, grid))
}

#[cfg(feature = "sftp")]
#[test]
fn photos_over_sftp_show_the_previews_of_their_cameras_first() {
    for round_trip in [30, 100] {
        let Some((proxy, _data, mut grid)) = over_sftp("FM_TEST_SFTP_SHOTS", round_trip) else {
            return;
        };
        let row = grid.wait(0..CELLS, a_row_is_there);
        let screen = grid.wait(0..CELLS, all_there);
        let bytes = proxy.traffic().bytes;
        eprintln!(
            "MEASURED SFTP, {round_trip} ms: first row {} ms, 60 previews {} ms, {} KB",
            row.as_millis(),
            screen.as_millis(),
            bytes >> 10,
        );
        // The photos have more than 20 MB.
        assert!(bytes < 10 << 20, "{bytes}");
    }
}

#[cfg(feature = "sftp")]
#[test]
fn a_folder_of_ten_thousand_files_is_listed_over_sftp() {
    for round_trip in [1, 30] {
        let Some((_proxy, _data, mut grid)) = over_sftp("FM_TEST_SFTP_MANY", round_trip) else {
            return;
        };
        let took = grid.wait(9_999..10_000, |states| states.len() == 1);
        eprintln!(
            "MEASURED SFTP, {round_trip} ms: 10,000 names after {} ms",
            took.as_millis(),
        );
        assert!(took < Duration::from_secs(20), "{took:?}");
    }
}
