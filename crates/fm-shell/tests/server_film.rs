//! A film from a real copyparty: it waits while the server is away, and seeks leave no requests
//! behind. `.github/thumbs.sh` starts the server.
#![cfg(feature = "video")]
#![allow(clippy::unwrap_used)] // Clippy spares only the test functions themselves.

use std::env;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::{Duration, Instant};

use fm_core::{Cancel, Size, VPath};
use fm_engine::{Command as Order, Engine, EngineConfig, Event, FolderView};
use fm_testkit::SlowProxy;
use fm_video::{Command, Options, Playback, Player, Stage, TrackKind};

const TIMEOUT: Duration = Duration::from_secs(60);
/// The server is away for longer than a single request is repeated.
const AWAY: Duration = Duration::from_secs(15);

struct Film {
    player: Player,
    woken: Receiver<()>,
}

impl Film {
    fn until(&self, what: &str, done: impl Fn(&Playback) -> bool) -> Playback {
        let start = Instant::now();
        loop {
            let now = self.player.playback();
            if done(&now) {
                return now;
            }
            assert!(
                start.elapsed() < TIMEOUT,
                "waited too long: {what}, {now:?}"
            );
            let _ = self.woken.recv_timeout(Duration::from_millis(20));
        }
    }
}

#[test]
fn a_film_goes_on_when_the_server_comes_back() {
    let Some(port) = env::var("FM_TEST_THUMBS")
        .ok()
        .and_then(|url| url.rsplit(':').next()?.parse().ok())
    else {
        eprintln!("skipped: FM_TEST_THUMBS is not set, see .github/thumbs.sh");
        return;
    };
    let proxy = SlowProxy::new(port, Duration::from_millis(20)).unwrap();
    let data = tempfile::tempdir().unwrap();
    let config = EngineConfig {
        canvas: Size::new(640, 360),
        cache_bytes: Some(64 << 20),
    };
    let engine = Engine::start(config, Arc::new(|| {}));
    engine.set_data_dir(Some(data.path().to_owned()));
    engine.send(Order::OpenUrl {
        url: format!("copyparty://127.0.0.1:{}/films", proxy.port()),
        view: FolderView::default(),
        first: None,
    });
    let start = Instant::now();
    let mut events = Vec::new();
    let mut opened = None;
    let first = loop {
        engine.drain(&mut events);
        for event in events.drain(..) {
            match event {
                Event::SetOpened { set, .. } => opened = Some(set),
                Event::OpenFailed { error, .. } => panic!("{error}"),
                _ => {}
            }
        }
        let set = opened.and_then(|set| engine.snapshot(set));
        if let Some(first) = set.and_then(|set| set.store.location(*set.order.first()?)) {
            break first;
        }
        assert!(start.elapsed() < TIMEOUT, "the folder does not open");
        thread::sleep(Duration::from_millis(20));
    };
    let servers = engine.servers();
    let film_at = |name: &str| {
        let mut at = first.clone();
        at.path = VPath::remote(format!("/films/{name}").into_bytes());
        at
    };

    let (sender, woken) = channel();
    let option = |name: &str, value: &str| (name.to_owned(), value.to_owned());
    let options = Options {
        // Little in advance, so that the film needs the server soon.
        mpv: vec![option("ao", "null"), option("demuxer-max-bytes", "1MiB")],
        watch: Vec::new(),
    };
    let wake = Arc::new(move || {
        let _ = sender.send(());
    });
    let player = Player::new(options, wake).unwrap();
    let gpu = fm_gpu_test::headless();
    if let Some(gpu) = &gpu {
        player.set_output(gpu, [320, 180]);
    }
    let at = film_at("film.mp4");
    let lender = servers.clone();
    let open = move |cancel: &Cancel| lender.read(&at, cancel);
    player.load_source(Arc::new(open), "mp4", Duration::ZERO);
    let film = Film { player, woken };
    let now = film.until("the film opens", |now| {
        !matches!(now.stage, Stage::Idle | Stage::Opening)
    });
    if let Stage::Failed(reason) = &now.stage {
        let required = env::var("FM_VIDEO_TESTS").is_ok_and(|value| value == "required");
        assert!(!required, "{reason}");
        return;
    }
    let now = film.until("a loaded part", |now| !now.cached.is_empty());
    assert_eq!(now.cached[0].start, Duration::ZERO);

    // A file beside the film, through the same player.
    let at = film_at("film.de.srt");
    let lender = servers.clone();
    let open = move |cancel: &Cancel| lender.read(&at, cancel);
    let address = film.player.lend("film.de.srt", Arc::new(open));
    let order = vec![b"sub-add".to_vec(), address, b"select".to_vec()];
    film.player.command(Command::Run(order));
    film.until("the subtitles", |now| {
        now.about.tracks.iter().any(|track| {
            let is_ours = track.title.as_deref() == Some("film.de.srt");
            track.kind == TrackKind::Subtitle && track.chosen && is_ours
        })
    });

    film.until("two seconds", |now| now.position > Duration::from_secs(2));
    proxy.cut(true);
    let stopped = film.until("the end of what is there", |now| now.waits);
    thread::sleep(AWAY);
    let now = film.player.playback();
    assert!(
        now.waits && !now.lost && now.stage == Stage::Ready,
        "{now:?}"
    );
    proxy.cut(false);
    let now = film.until("the server again", |now| !now.waits);
    let gone = now.position.saturating_sub(stopped.position);
    assert!(
        now.position >= stopped.position && gone < Duration::from_secs(2),
        "{stopped:?} and then {now:?}"
    );
    let goal = now.position + Duration::from_secs(1);
    film.until("the film goes on", |now| now.position > goal);

    for step in 0..20 {
        let to = f64::from(step * 37 % 80);
        film.player.command(Command::SeekTo { to, exact: false });
        thread::sleep(Duration::from_millis(100));
    }
    film.player.command(Command::SeekTo {
        to: 40.0,
        exact: true,
    });
    film.until("the last seek", |now| {
        now.position > Duration::from_secs(39) && !now.waits
    });
    let open = proxy.traffic().open_connections;
    assert!(open <= 2, "{open} connections are open");

    // Closing must not wait for a server that is away.
    proxy.cut(true);
    film.player.command(Command::SeekTo {
        to: 5.0,
        exact: true,
    });
    thread::sleep(Duration::from_millis(500));
    let start = Instant::now();
    drop(film);
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "the end takes long"
    );
}
