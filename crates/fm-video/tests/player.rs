//! Plays a generated clip through the software path: two seconds of red, then two of blue, with a
//! white square that moves, HEVC and AAC at 20 frames per second.

use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};
use std::{env, fs};

use fm_core::{ByteSource, Cancel, MemorySource, VfsError, VfsErrorKind};
use fm_gpu::{GpuContext, Mat3, REC2020_TO_SRGB};
use fm_scene::SurfaceFrame;
use fm_video::{Command, Options, Playback, Player, Stage, TrackKind};

const TIMEOUT: Duration = Duration::from_secs(30);
const SIZE: [u32; 2] = [320, 180];
/// Set to `required` where libmpv must exist, so that CI cannot skip by accident.
const VARIABLE: &str = "FM_VIDEO_TESTS";

struct Bench {
    gpu: GpuContext,
    player: Player,
    woken: Receiver<()>,
}

impl Bench {
    /// `None` without a GPU or without libmpv.
    fn open(file: &Path) -> Option<Self> {
        let gpu = fm_gpu_test::headless()?;
        let (sender, woken) = channel();
        let options = Options {
            mpv: vec![("ao".into(), "null".into())],
            watch: vec!["sub-scale", "video-params/pixelformat"],
        };
        let wake = Arc::new(move || {
            let _ = sender.send(());
        });
        let player = Player::new(options, wake).expect("a thread");
        player.set_output(&gpu, SIZE);
        player.load(file);
        let bench = Self { gpu, player, woken };
        let playback = bench.until("the clip opens", |now| {
            !matches!(now.stage, Stage::Idle | Stage::Opening)
        });
        if let Stage::Failed(reason) = &playback.stage
            && reason.contains("was not found")
        {
            let required = env::var(VARIABLE).is_ok_and(|value| value == "required");
            assert!(!required, "{reason}");
            eprintln!("skipped, {reason}");
            return None;
        }
        Some(bench)
    }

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
            // The position changes without a call.
            let _ = self.woken.recv_timeout(Duration::from_millis(20));
        }
    }

    fn frame_after(&self, revision: u64) -> SurfaceFrame {
        let is_new = |frame: &SurfaceFrame| frame.revision > revision;
        self.until("a new frame", |_| {
            self.player.frame().is_some_and(|f| is_new(&f))
        });
        self.player.frame().expect("a frame")
    }

    /// The colour at the lower left, where the square never comes.
    fn color(&self, frame: &SurfaceFrame) -> [u8; 3] {
        let image = fm_gpu_test::read_back(&self.gpu, frame.view.texture());
        let [r, g, b, _] = image.pixels[(image.width * (image.height - 5) + 5) as usize];
        [r, g, b]
    }

    fn until_color(&self, what: &str, is_right: impl Fn([u8; 3]) -> bool) {
        self.until(what, |_| {
            let frame = self.player.frame();
            frame.is_some_and(|frame| is_right(self.color(&frame)))
        });
    }
}

fn is_red([r, g, b]: [u8; 3]) -> bool {
    r > 200 && g < 60 && b < 60
}

fn is_blue([r, g, b]: [u8; 3]) -> bool {
    r < 60 && g < 60 && b > 200
}

/// mpv 0.37 and 0.42 end the program with such a film when they know of its turn.
#[test]
fn a_film_from_an_upright_phone_plays() {
    let clip = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/clip.mp4");
    let mut bytes = fs::read(clip).unwrap();
    let matrix = |values: [i32; 9]| values.map(i32::to_be_bytes).concat();
    let one = 1 << 16;
    let none = matrix([one, 0, 0, 0, one, 0, 0, 0, 1 << 30]);
    let quarter = matrix([0, one, 0, -one, 0, 0, 0, 0, 1 << 30]);
    // In the header of the first track.
    let header = bytes.windows(4).position(|name| name == b"tkhd").unwrap();
    let at = bytes[header..].windows(none.len()).position(|m| m == none);
    let at = header + at.unwrap();
    bytes[at..at + quarter.len()].copy_from_slice(&quarter);
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join("upright");
    fs::create_dir_all(&folder).unwrap();
    let file = folder.join("upright.mp4");
    fs::write(&file, bytes).unwrap();

    let Some(bench) = Bench::open(&file) else {
        return;
    };
    let playback = bench.until("the size and the turn", |now| {
        now.upright_size() == Some([SIZE[1], SIZE[0]])
    });
    assert_eq!(playback.size, Some(SIZE));
    let mut frame = bench.frame_after(0);
    for _ in 0..3 {
        frame = bench.frame_after(frame.revision);
    }
    assert!(is_red(bench.color(&frame)), "{:?}", bench.color(&frame));

    // The next file has no turn.
    let clip = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/clip.mp4");
    bench.player.load(&clip);
    bench.until("the clip without a turn", |now| {
        now.stage == Stage::Ready && now.upright_size() == Some(SIZE)
    });
}

/// The colours of a frame in sRGB, as the compositor shows them.
fn on_screen(frame: &SurfaceFrame, stored: [u8; 3]) -> [u8; 3] {
    let times = |matrix: &Mat3, v: [f32; 3]| {
        [0, 1, 2].map(|row| {
            (0..3)
                .map(|column| matrix[column][row] * v[column])
                .sum::<f32>()
        })
    };
    let light = stored.map(|value| match f32::from(value) / 255.0 {
        value if value <= 0.04045 => value / 12.92,
        value => ((value + 0.055) / 1.055).powf(2.4),
    });
    let light = times(&REC2020_TO_SRGB, times(&frame.to_working, light));
    light.map(|light| {
        let light = light.clamp(0.0, 1.0);
        let value = if light <= 0.003_130_8 {
            light * 12.92
        } else {
            1.055 * light.powf(1.0 / 2.4) - 0.055
        };
        (value * 255.0).round() as u8
    })
}

/// Four upright stripes in BT.2020: grays and colours, once with the curve of HDR and once with that
/// of SDR. The numbers come from the formulas of BT.2100 and BT.2020 and not from the program.
#[test]
fn wide_and_hdr_films_have_their_colours() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let pq = [[111; 3], [231; 3], [255, 0, 52], [251; 3]];
    let wide = [[127; 3], [230; 3], [250, 20, 71], [0, 187, 90]];
    let Some(bench) = Bench::open(&folder.join("pq.mp4")) else {
        return;
    };
    // The second film follows in the same player, which has to forget the first one.
    for (name, stripes) in [("pq.mp4", pq), ("wide.mp4", wide)] {
        bench.player.load(&folder.join(name));
        let mut seen = Vec::new();
        let start = Instant::now();
        loop {
            if let Some(frame) = bench.player.frame() {
                let image = fm_gpu_test::read_back(&bench.gpu, frame.view.texture());
                let row = image.width * (image.height / 2);
                let stripe = |at: u32| {
                    let at = row + image.width * (2 * at + 1) / 8;
                    let [r, g, b, _] = image.pixels[at as usize];
                    on_screen(&frame, [r, g, b])
                };
                seen = (0..4).map(stripe).collect();
                let pairs = seen.iter().flatten().zip(stripes.iter().flatten());
                if pairs.into_iter().all(|(a, b)| a.abs_diff(*b) <= 8) {
                    break;
                }
            }
            assert!(
                start.elapsed() < TIMEOUT,
                "{name} shows {seen:?} and not {stripes:?}"
            );
            let _ = bench.woken.recv_timeout(Duration::from_millis(20));
        }
    }
}

#[test]
fn a_clip_plays_pauses_and_seeks() {
    let clip = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/clip.mp4");
    // A name that is not plain ASCII, next to other files.
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join("video");
    fs::create_dir_all(&folder).unwrap();
    let file = folder.join("Käse 猫.mp4");
    fs::copy(clip, &file).unwrap();
    let Some(bench) = Bench::open(&file) else {
        return;
    };
    let player = &bench.player;

    let playback = bench.until("the size", |now| now.size.is_some());
    assert_eq!(playback.stage, Stage::Ready);
    assert_eq!(playback.size, Some(SIZE));
    let length = playback.duration.unwrap().as_secs_f64();
    assert!((3.9..4.2).contains(&length), "{length}");

    let tracks = &playback.about.tracks;
    assert_eq!(tracks.len(), 1, "{tracks:?}");
    assert!(tracks[0].kind == TrackKind::Audio && tracks[0].chosen);

    let mut frame = bench.frame_after(0);
    assert_eq!(frame.size, SIZE);
    assert!(is_red(bench.color(&frame)), "{:?}", bench.color(&frame));
    for _ in 0..5 {
        frame = bench.frame_after(frame.revision);
    }
    bench.until("time passes", |now| {
        now.position > Duration::from_millis(200)
    });

    player.command(Command::Pause(true));
    bench.until("the pause", |now| now.paused);
    let seek = |to| player.command(Command::SeekTo { to, exact: true });
    seek(3.0);
    bench.until_color("blue after a seek", is_blue);
    bench.until("the position", |now| {
        (now.position.as_secs_f64() - 3.0).abs() < 0.1
    });
    seek(0.5);
    bench.until_color("red after a seek back", is_red);

    // Nothing is drawn while the clip rests.
    std::thread::sleep(Duration::from_millis(500));
    let rest = player.frame().unwrap().revision;
    while bench.woken.try_recv().is_ok() {}
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!(player.frame().unwrap().revision, rest);
    assert!(bench.woken.try_recv().is_err(), "woken without a reason");

    // Another size is drawn at once, also while paused.
    player.set_output(&bench.gpu, [160, 90]);
    let small = bench.frame_after(rest);
    assert_eq!(small.size, [160, 90]);
    assert!(is_red(bench.color(&small)));

    seek(3.5);
    player.command(Command::TogglePause);
    bench.until("the end", |now| now.ended);
    assert!(is_blue(bench.color(&player.frame().unwrap())));
    player.command(Command::TogglePause);
    bench.until("the start again", |now| now.is_playing());

    player.stop();
    assert_eq!(player.playback().stage, Stage::Idle);
    assert!(player.frame().is_none());

    let broken = folder.join("broken.mp4");
    fs::write(&broken, b"no film").unwrap();
    player.load(&broken);
    bench.until("an error", |now| matches!(now.stage, Stage::Failed(_)));
    player.load(&file);
    bench.until("the clip after an error", |now| now.is_playing());
    bench.frame_after(0);
}

#[test]
fn a_song_has_a_cover_and_goes_on_where_it_was_left() {
    let song = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/song.mp3");
    let Some(bench) = Bench::open(&song) else {
        return;
    };
    let playback = bench.until("the cover", |now| {
        now.stage == Stage::Ready && now.size.is_some()
    });
    assert_eq!(playback.size, Some([400, 400]));
    assert_eq!(playback.about.title.as_deref(), Some("Night Train"));
    assert_eq!(playback.about.artist.as_deref(), Some("The Test Tones"));
    assert_eq!(playback.about.album.as_deref(), Some("Six Seconds"));
    bench.player.load_at(&song, Duration::from_secs(4));
    bench.until("the later start", |now| {
        now.position >= Duration::from_millis(3900)
    });

    // The same song from memory, as one from a server.
    let bytes = fs::read(&song).unwrap();
    let open = move |_: &Cancel| -> Result<Arc<dyn ByteSource>, VfsError> {
        Ok(Arc::new(MemorySource::new(bytes.clone())))
    };
    bench
        .player
        .load_source(Arc::new(open), "mp3", Duration::from_secs(2));
    let playback = bench.until("the song from memory", |now| {
        now.stage == Stage::Ready && now.position >= Duration::from_millis(1900)
    });
    assert_eq!(playback.about.title.as_deref(), Some("Night Train"));
    bench.player.load_source(
        Arc::new(|_| Err(VfsErrorKind::Offline.into())),
        "",
        Duration::ZERO,
    );
    bench.until("an error of the server", |now| {
        matches!(now.stage, Stage::Failed(_))
    });
}

#[test]
fn any_property_can_be_set_and_watched() {
    let clip = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/clip.mp4");
    let Some(bench) = Bench::open(&clip) else {
        return;
    };
    let player = &bench.player;
    let value = |now: &Playback, name: &str| now.watched.get(name).cloned();
    bench.until("a property of the picture", |now| {
        value(now, "video-params/pixelformat").is_some()
    });
    player.command(Command::set("sub-scale", 1.5));
    bench.until("the new value", |now| {
        value(now, "sub-scale").is_some_and(|text| text.starts_with("1.5"))
    });

    assert_eq!(value(&player.playback(), "volume-max"), None);
    player.command(Command::run(&["set", "volume-max", "150"]));
    player.command(Command::Read("volume-max"));
    bench.until("a value that was asked for", |now| {
        value(now, "volume-max").is_some_and(|text| text.starts_with("150"))
    });

    assert!(player.playback().refused.is_empty());
    player.command(Command::set("sub-scale", "large"));
    player.command(Command::run(&["no-such-command", "1"]));
    let refused = bench.until("the refusals", |now| now.refused.len() == 2);
    assert!(refused.refused.contains("sub-scale"));
    assert!(refused.refused.contains("no-such-command 1"));
    player.command(Command::set("sub-scale", 1));
    bench.until("a value that fits", |now| now.refused.len() == 1);

    // What was read once belongs to one file, and what is watched stays.
    player.load(&clip);
    bench.until("the next file", |now| {
        now.stage == Stage::Ready
            && value(now, "volume-max").is_none()
            && value(now, "sub-scale").is_some()
    });
}
