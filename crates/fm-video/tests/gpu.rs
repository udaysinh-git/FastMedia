//! Films whose frames stay on the GPU. WARP stands in for a real one, so this proves the way of the
//! frames and their colours, but neither decoding on the GPU nor speed. Systems without such a way
//! have to play the same films through main memory.

// The setting in clippy.toml covers only the test functions themselves.
#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};
use std::{env, fs};

use fm_core::{ByteSource, Cancel, MemorySource, VfsError};
use fm_gpu::{DisplayTransform, GpuContext, GpuOptions, Rect, SDR_FORMAT, ShaderLibrary};
use fm_gpu_test::{Image, TEST_ADAPTER};
use fm_scene::{Compositor, Filter, Media, MediaQuad, Scene, SurfaceFrame};
use fm_video::{Command, FramePath, Frames, Options, Playback, Player, Stage};

const TIMEOUT: Duration = Duration::from_secs(60);
const SIZE: [u32; 2] = [320, 180];
/// Set to `required` where libmpv must exist, so that CI cannot skip by accident.
const VARIABLE: &str = "FM_VIDEO_TESTS";
/// What [`Frames::Gpu`] leads to here.
const EXPECTED: FramePath = if cfg!(windows) {
    FramePath::Gpu
} else {
    FramePath::Memory
};

struct Bench {
    gpu: GpuContext,
    /// Its shaders take longer than many frames.
    compositor: RefCell<Compositor>,
    player: Player,
    woken: Receiver<()>,
}

impl Bench {
    /// `None` without a GPU or without libmpv.
    fn open(file: &Path, frames: Frames, size: [u32; 2]) -> Option<Self> {
        let gpu = fm_gpu_test::headless()?;
        let (sender, woken) = channel();
        let options = Options {
            mpv: vec![("ao".into(), "null".into())],
            watch: vec!["hwdec", "vf", "video-params/gamma"],
        };
        let wake = Arc::new(move || {
            let _ = sender.send(());
        });
        let player = Player::new(options, wake).unwrap();
        player.set_frames(frames);
        player.set_output(&gpu, size);
        player.load(file);
        let compositor = RefCell::new(compositor(&gpu));
        let bench = Self {
            gpu,
            compositor,
            player,
            woken,
        };
        let playback = bench.until("the film opens", |now| {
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
                "waited too long: {what}, {now:?}, {:?}",
                self.player.report()
            );
            let _ = self.woken.recv_timeout(Duration::from_millis(20));
        }
    }

    fn frame_after(&self, revision: u64) -> SurfaceFrame {
        let newer = || self.player.frame().filter(|f| f.revision > revision);
        self.until("a new frame", |_| newer().is_some());
        newer().unwrap()
    }

    /// What the window would show.
    fn picture(&self, frame: &SurfaceFrame) -> Image {
        draw(&self.gpu, &mut self.compositor.borrow_mut(), frame)
    }

    /// The colour at the lower left, where the square never comes.
    fn color(&self, frame: &SurfaceFrame) -> [u8; 3] {
        let image = self.picture(frame);
        let [r, g, b, _] = image.pixels[(image.width * (image.height - 5) + 5) as usize];
        [r, g, b]
    }

    fn until_color(&self, what: &str, is_right: impl Fn([u8; 3]) -> bool) {
        self.until(what, |_| {
            let frame = self.player.frame();
            frame.is_some_and(|frame| is_right(self.color(&frame)))
        });
    }

    /// A paused film, and the picture at this time.
    fn still(&self, at: f64) -> Image {
        self.player.command(Command::Pause(true));
        self.until("the pause", |now| now.paused);
        self.player.command(Command::SeekTo {
            to: at,
            exact: true,
        });
        self.until("the position", |now| {
            (now.position.as_secs_f64() - at).abs() < 0.1
        });
        // The frame of the seek has come when no other one follows.
        let mut last = self.frame_after(0);
        let mut since = Instant::now();
        while since.elapsed() < Duration::from_millis(1500) {
            std::thread::sleep(Duration::from_millis(50));
            let now = self.player.frame().unwrap();
            if now.revision != last.revision {
                (last, since) = (now, Instant::now());
            }
        }
        self.picture(&last)
    }
}

fn compositor(gpu: &GpuContext) -> Compositor {
    let mut shaders = ShaderLibrary::new();
    fm_scene::add_shaders(&mut shaders);
    Compositor::new(gpu, &shaders, SDR_FORMAT).unwrap()
}

fn draw(gpu: &GpuContext, compositor: &mut Compositor, frame: &SurfaceFrame) -> Image {
    let [width, height] = frame.size;
    let dst = Rect::new(0.0, 0.0, width as f32, height as f32);
    let quad = MediaQuad {
        filter: Filter::Exact,
        ..MediaQuad::new(frame.clone(), dst)
    };
    let scene = Scene {
        canvas: [0; 3],
        browser: false,
        scrim: 0.0,
        media: Media::Flight(&quad),
        chrome: false,
    };
    fm_gpu_test::render(gpu, frame.size, SDR_FORMAT, |target| {
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        let display = DisplayTransform::SRGB;
        compositor.render(gpu, &mut encoder, target, &display, &scene);
        gpu.queue.submit([encoder.finish()]);
    })
}

fn is_red([r, g, b]: [u8; 3]) -> bool {
    r > 200 && g < 60 && b < 60
}

fn is_blue([r, g, b]: [u8; 3]) -> bool {
    r < 60 && g < 60 && b > 200
}

fn clip() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/clip.mp4")
}

#[test]
fn a_film_plays_pauses_and_seeks() {
    let Some(bench) = Bench::open(&clip(), Frames::Gpu, SIZE) else {
        return;
    };
    let player = &bench.player;
    let mut frame = bench.frame_after(0);
    assert_eq!(player.playback().frames, EXPECTED);
    assert_eq!(player.report().path, EXPECTED);
    assert_eq!(frame.size, SIZE);
    assert!(is_red(bench.color(&frame)), "{:?}", bench.color(&frame));
    // More than there are textures, and each is let go before the next.
    for _ in 0..12 {
        frame = bench.frame_after(frame.revision);
        assert!(is_red(bench.color(&frame)), "{:?}", bench.color(&frame));
    }

    player.command(Command::Pause(true));
    bench.until("the pause", |now| now.paused);
    let seek = |to| player.command(Command::SeekTo { to, exact: true });
    seek(3.0);
    bench.until_color("blue after a seek", is_blue);
    seek(0.5);
    bench.until_color("red after a seek back", is_red);
    std::thread::sleep(Duration::from_millis(500));
    let rest = player.frame().unwrap().revision;
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(player.frame().unwrap().revision, rest);

    // Sizes that no video has, also while paused.
    let mut last = rest;
    for size in [[161, 91], [853, 479], [64, 200]] {
        player.set_output(&bench.gpu, size);
        // One more of the old size can come first.
        let is_right = |frame: &SurfaceFrame| frame.revision > last && frame.size == size;
        bench.until("the new size", |_| {
            player.frame().is_some_and(|f| is_right(&f))
        });
        let frame = player.frame().unwrap();
        assert!(is_red(bench.color(&frame)), "{:?}", bench.color(&frame));
        last = frame.revision;
    }

    seek(3.5);
    player.command(Command::TogglePause);
    bench.until("the end", |now| now.ended);
    assert!(is_blue(bench.color(&player.frame().unwrap())));

    player.stop();
    assert!(player.frame().is_none());
    let bytes = fs::read(clip()).unwrap();
    let open = move |_: &Cancel| -> Result<Arc<dyn ByteSource>, VfsError> {
        Ok(Arc::new(MemorySource::new(bytes.clone())))
    };
    player.load_source(Arc::new(open), "mp4", Duration::from_secs(3));
    bench.until_color("the same film from a server", is_blue);
    assert_eq!(player.playback().frames, EXPECTED);
}

#[test]
fn an_error_brings_the_film_back_to_main_memory() {
    let Some(bench) = Bench::open(&clip(), Frames::Gpu, SIZE) else {
        return;
    };
    let player = &bench.player;
    let frame = bench.frame_after(0);
    let before = bench.until("time passes", |now| {
        now.position > Duration::from_millis(500)
    });
    player.break_frames();
    let after = bench.until("the other way", |now| now.frames == FramePath::Memory);
    assert!(player.frame().is_some(), "the last frame stays");
    let later = bench.frame_after(frame.revision + 1);
    bench.until("the film goes on", |now| now.position > before.position);
    assert_eq!(after.stage, Stage::Ready);
    assert!(bench.color(&later) != [0; 3]);
    bench.until("the end", |now| now.ended);
    bench.until_color("the last picture", is_blue);
    assert_eq!(player.report().path, FramePath::Memory);

    player.load(&clip());
    bench.until("the next film", |now| now.stage == Stage::Ready);
    bench.until_color("red", is_red);
    assert_eq!(player.playback().frames, FramePath::Memory);
}

#[test]
fn a_paused_film_also_falls_back() {
    let Some(bench) = Bench::open(&clip(), Frames::Gpu, SIZE) else {
        return;
    };
    let player = &bench.player;
    bench.still(3.0);
    let rest = player.frame().unwrap().revision;
    player.break_frames();
    player.set_output(&bench.gpu, [160, 90]);
    bench.until("the way", |now| now.frames == FramePath::Memory);
    bench.until("a small picture", |_| {
        let is_right = |f: SurfaceFrame| f.revision > rest && f.size == [160, 90];
        player.frame().is_some_and(is_right)
    });
    // Where it stays, after all seeks.
    std::thread::sleep(Duration::from_millis(1500));
    assert!(is_blue(bench.color(&player.frame().unwrap())));
    let now = player.playback();
    assert!(now.paused);
    assert!((now.position.as_secs_f64() - 3.0).abs() < 0.1, "{now:?}");
}

#[test]
fn another_device_takes_the_film_over() {
    let Some(bench) = Bench::open(&clip(), Frames::Gpu, SIZE) else {
        return;
    };
    let old = bench.frame_after(0);
    let options = GpuOptions {
        software: TEST_ADAPTER,
        ..Default::default()
    };
    let gpu = bench.gpu.reopen(&options).unwrap();
    bench.player.set_output(&gpu, SIZE);
    let is_new = |frame: &SurfaceFrame| frame.generation == gpu.generation;
    bench.until("a frame of the new device", |_| {
        bench.player.frame().as_ref().is_some_and(is_new)
    });
    let frame = bench.player.frame().unwrap();
    assert!(frame.revision > old.revision);
    assert_ne!(
        draw(&gpu, &mut compositor(&gpu), &frame).pixels[0],
        [0, 0, 0, 255]
    );
    assert_eq!(bench.player.playback().frames, EXPECTED);
}

#[test]
fn filters_and_turns_work_with_frames_of_the_gpu() {
    let Some(bench) = Bench::open(&clip(), Frames::Gpu, SIZE) else {
        return;
    };
    let player = &bench.player;
    bench.frame_after(0);
    let watched = |now: &Playback, name: &str| now.watched.get(name).cloned();
    let first = player.playback();
    if cfg!(windows) {
        assert_eq!(
            watched(&first, "hwdec").as_deref(),
            Some("d3d11va,auto-copy")
        );
    }
    player.command(Command::set("vf", "@turn:lavfi=[negate]"));
    bench.until("the filter", |now| {
        watched(now, "hwdec").as_deref() == Some("auto-copy")
    });
    // Red becomes cyan, and blue yellow.
    bench.until_color("other colours", |[r, g, _]| g > 150 || r > 150 && g > 150);
    assert!(player.playback().refused.is_empty());
    player.command(Command::set("vf", ""));
    player.command(Command::SeekTo {
        to: 0.2,
        exact: true,
    });
    bench.until_color("the usual colours", is_red);
    player.command(Command::set("hwdec", "no"));
    bench.until("no decoder of the GPU", |now| {
        watched(now, "hwdec").as_deref() == Some("no")
    });
    assert!(player.playback().refused.is_empty());
}

#[test]
fn a_song_before_a_film_changes_nothing() {
    let song = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/song.mp3");
    let Some(bench) = Bench::open(&song, Frames::Gpu, SIZE) else {
        return;
    };
    bench.frame_after(0);
    assert_eq!(bench.player.playback().frames, FramePath::Memory);
    bench.player.load(&clip());
    bench.until_color("the film", is_red);
    assert_eq!(bench.player.playback().frames, EXPECTED);
    bench.player.load(&song);
    let now = bench.until("the song", |now| {
        now.stage == Stage::Ready && now.size == Some([400, 400])
    });
    assert_eq!(now.about.title.as_deref(), Some("Night Train"));
}

/// The settings and a GPU that is only software both lead to main memory.
#[test]
fn a_software_gpu_is_not_used_by_itself() {
    let Some(bench) = Bench::open(&clip(), Frames::Automatic, SIZE) else {
        return;
    };
    bench.frame_after(0);
    if bench.gpu.caps.software || !cfg!(windows) {
        assert_eq!(bench.player.playback().frames, FramePath::Memory);
    }
}

/// With the setting off, HDR films go to main memory before a frame is seen, and the next film is on
/// the GPU again.
#[test]
fn hdr_films_follow_their_setting() {
    let Some(folder) = env::var_os("FM_FILM_CLIPS") else {
        eprintln!("skipped, FM_FILM_CLIPS is not set");
        return;
    };
    let mut bars = folder;
    bars.push("-bars");
    let file = |name| Path::new(&bars).join(name);
    let Some(bench) = Bench::open(&file("hdr-pq.mkv"), Frames::AnyGpu, SIZE) else {
        return;
    };
    let player = &bench.player;
    fm_core::tune::HDR_ON_GPU.set(0.0);
    for name in ["hdr-pq.mkv", "hdr-hlg.mkv"] {
        // Not from its beginning, which the change of the way must not forget.
        player.load_at(&file(name), Duration::from_secs(1));
        bench.until("the film", |now| now.stage == Stage::Ready);
        bench.frame_after(0);
        let now = player.playback();
        assert_eq!(now.frames, FramePath::Memory, "{name}");
        assert_eq!(player.report().path, FramePath::Memory, "{name}");
        let place = bench.until("a position", |now| now.position > Duration::ZERO);
        assert!(place.position >= Duration::from_millis(900), "{place:?}");

        player.load(&clip());
        bench.until_color("a usual film", is_red);
        assert_eq!(player.playback().frames, EXPECTED);
    }
    fm_core::tune::HDR_ON_GPU.set(1.0);
    player.load(&file("hdr-pq.mkv"));
    bench.until("the film", |now| now.stage == Stage::Ready);
    bench.frame_after(0);
    assert_eq!(player.playback().frames, EXPECTED);
}

/// The clips of `.github/films.sh`. All hold the same numbers for red, green and blue. The GPU has to
/// give exact colours for each. Main memory leaves BT.601 as it is, and the fast options of swscale
/// round, so it only has to come near for BT.709.
#[test]
fn the_colours_are_right() {
    /// From the light of BT.601 (525 lines) and of BT.2020 to that of BT.709.
    const FROM_601: [[f64; 3]; 3] = [
        [0.9395, 0.0502, 0.0103],
        [0.0178, 0.9658, 0.0164],
        [-0.0016, -0.0044, 1.0060],
    ];
    const FROM_2020: [[f64; 3]; 3] = [
        [1.6605, -0.5876, -0.0728],
        [-0.1246, 1.1329, -0.0083],
        [-0.0182, -0.1006, 1.1187],
    ];

    /// What the bars hold, calculated from their codes, for the places below.
    const BARS: [[u8; 3]; 31] = [
        [102, 102, 102],
        [191, 191, 191],
        [191, 191, 0],
        [0, 191, 190],
        [0, 191, 0],
        [191, 0, 192],
        [191, 0, 1],
        [0, 0, 191],
        [102, 102, 102],
        [0, 254, 255],
        [0, 58, 107],
        [191, 191, 191],
        [191, 191, 191],
        [191, 191, 191],
        [191, 191, 191],
        [191, 191, 191],
        [191, 191, 191],
        [1, 0, 255],
        [254, 255, 0],
        [67, 13, 123],
        [7, 7, 7],
        [57, 57, 57],
        [106, 106, 106],
        [156, 156, 156],
        [205, 205, 205],
        [255, 255, 255],
        [255, 1, 0],
        [38, 38, 38],
        [0, 0, 0],
        [255, 255, 255],
        [38, 38, 38],
    ];

    let Some(folder) = env::var_os("FM_FILM_CLIPS") else {
        eprintln!("skipped, FM_FILM_CLIPS is not set");
        return;
    };
    let mut bars = folder;
    bars.push("-bars");
    let shown = |name: &str, frames| {
        let bench = Bench::open(&Path::new(&bars).join(name), frames, [640, 360])?;
        let image = bench.still(1.0);
        Some((image, bench.player.playback().frames))
    };
    let mut wrong = Vec::new();
    for (name, matrix) in [
        ("bt601-limited.mkv", Some(FROM_601)),
        ("bt601-full.mkv", Some(FROM_601)),
        ("bt709-limited.mkv", None),
        ("bt709-full.mkv", None),
        ("bt709-10bit.mkv", None),
        ("bt2020-limited.mkv", Some(FROM_2020)),
    ] {
        for frames in [Frames::Memory, Frames::Gpu] {
            let Some((image, path)) = shown(name, frames) else {
                return;
            };
            let expected = match frames {
                Frames::Gpu => EXPECTED,
                _ => FramePath::Memory,
            };
            assert_eq!(path, expected, "{name}");
            // The middle of each bar, since the ways enlarge the colours at an edge differently.
            // The lowest row has other widths.
            let middles = [40, 114, 182, 250, 318, 386, 454, 522, 600];
            let upper = [100, 222, 252].map(|y| middles.map(|x| [x, y]));
            let lowest = [40, 130, 250, 600].map(|x| [x, 312]);
            let mut most = 0;
            let limit = if path == FramePath::Gpu { 3 } else { 6 };
            for (at, before) in upper.into_iter().flatten().chain(lowest).zip(BARS) {
                let expected = matrix.map_or(before, |matrix| adapted(before, matrix));
                let is = around(&image, at);
                let far = (0..3).map(|c| is[c].abs_diff(expected[c])).max().unwrap();
                most = most.max(far);
                if far > limit && (path == FramePath::Gpu || matrix.is_none()) {
                    wrong.push(format!("{name} {path:?} {at:?}: {is:?}, not {expected:?}"));
                }
            }
            eprintln!("{name} {path:?}: at most {most} steps from the exact values");
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The same light with the primaries of BT.709, for a screen with a gamma of 2.4.
fn adapted(color: [u8; 3], matrix: [[f64; 3]; 3]) -> [u8; 3] {
    let light = color.map(|value| (f64::from(value) / 255.0).powf(2.4));
    matrix.map(|row| {
        let sum: f64 = row
            .iter()
            .zip(light)
            .map(|(part, light)| part * light)
            .sum();
        (sum.clamp(0.0, 1.0).powf(1.0 / 2.4) * 255.0).round() as u8
    })
}

/// Levels of Report ITU-R BT.2408-7, tables 1 and 2, on the way over the GPU: the grey card has
/// 26 cd/m2, the white 203, and faces lie between 10 and 110. mpv maps them with the curve of
/// BT.2390 to a white of 203 cd/m2 and a gamma of 2.2. Up to its knee nothing changes, and from
/// there on the lights come closer together but do not end in one white.
#[test]
fn hdr_films_have_the_usual_levels() {
    /// The way, and whether the clip has played for a while.
    const STATES: [(Frames, bool); 3] = [
        (Frames::Memory, false),
        (Frames::Gpu, false),
        (Frames::Gpu, true),
    ];
    /// In cd/m2, and what the formulas of BT.2390 give for them with a peak of 1000 and of 300.
    const LEVELS: [(u32, [u8; 2]); 14] = [
        (1, [23, 23]),
        (5, [47, 47]),
        (10, [65, 65]),
        (26, [100, 100]),
        (40, [122, 122]),
        (65, [152, 152]),
        (85, [172, 172]),
        (110, [191, 193]),
        (162, [217, 230]),
        (203, [228, 248]),
        (300, [243, 255]),
        (400, [250, 255]),
        (600, [254, 255]),
        (1000, [255, 255]),
    ];
    /// The light and the dark skin of the ColorChecker in sRGB.
    const SKIN: [([u32; 2], [u8; 3]); 2] =
        [([160, 300], [194, 150, 130]), ([480, 300], [115, 82, 68])];

    let Some(folder) = env::var_os("FM_FILM_CLIPS") else {
        eprintln!("skipped, FM_FILM_CLIPS is not set");
        return;
    };
    let mut bars = folder;
    bars.push("-bars");
    let mut wrong = Vec::new();
    let mut table = String::from(
        "\n| HDR clip | patch | BT.2390 | GPU | GPU, after playing | main memory |\n|---|---|---|---|---|---|\n",
    );
    let files = ["hdr-1000.mkv", "hdr-300.mkv", "hdr-hlg-levels.mkv"];
    for (column, name) in files.into_iter().enumerate() {
        let file = Path::new(&bars).join(name);
        let shown = STATES.map(|(frames, has_played)| {
            let bench = Bench::open(&file, frames, [640, 360])?;
            let curve = if name.contains("hlg") { "hlg" } else { "pq" };
            bench.until("the curve of the film", |now| {
                let is = now.watched.get("video-params/gamma");
                is.is_some_and(|is| is == curve)
            });
            let image = if has_played {
                bench.until("the end", |now| now.ended);
                bench.picture(&bench.player.frame().unwrap())
            } else {
                // mpv makes bright scenes darker over time, which would hide the curve.
                bench.player.command(Command::set("hdr-compute-peak", "no"));
                bench.still(1.0)
            };
            Some((image, bench.player.playback().frames))
        });
        let [Some((memory, _)), Some((gpu, path)), Some((later, _))] = shown else {
            return;
        };
        assert_eq!(path, EXPECTED);
        let mut check = |what: String, at, expected: [u8; 3]| {
            let [old, new, last] = [&memory, &gpu, &later].map(|image| around(image, at));
            table +=
                &format!("| {name} | {what} | {expected:?} | {new:?} | {last:?} | {old:?} |\n");
            let is_near = (0..3).all(|at| new[at].abs_diff(expected[at]) <= 6);
            if path == FramePath::Gpu && !is_near {
                wrong.push(format!("{name} {what}: {new:?}, expected {expected:?}"));
            }
            // These clips are brighter on average than most scenes. That may cost some light, but
            // nothing gets brighter, and no more goes than the average explains.
            let is_sane = (0..3).all(|at| {
                let (is, most) = (f64::from(last[at]), f64::from(expected[at]));
                is <= most + 6.0 && is >= most * 0.8 - 6.0
            });
            if path == FramePath::Gpu && !is_sane && name != "hdr-hlg-levels.mkv" {
                wrong.push(format!(
                    "{name} {what} after playing: {last:?}, not {expected:?}"
                ));
            }
        };
        if name == "hdr-hlg-levels.mkv" {
            // 38%, 75% and 100% are 26, 203 and 1000 cd/m2 on a screen for HLG.
            for (x, expected) in [(100, 100), (320, 228), (540, 255)] {
                check(format!("HLG at {x}"), [x, 180], [expected; 3]);
            }
            continue;
        }
        for (number, (level, expected)) in (0..).zip(LEVELS) {
            let at = [number % 7 * 92 + 42, number / 7 * 120 + 58];
            check(format!("{level} cd/m2"), at, [expected[column]; 3]);
        }
        for (at, expected) in SKIN {
            check("skin".into(), at, expected);
        }
    }
    // CI shows it.
    let gallery = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/gallery");
    fs::create_dir_all(&gallery).unwrap();
    fs::write(gallery.join("film-levels.md"), table).unwrap();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The mean of some pixels, since codecs and dithering add noise.
fn around(image: &Image, [x, y]: [u32; 2]) -> [u8; 3] {
    let mut sum = [0u32; 3];
    for (dx, dy) in (0..5).flat_map(|dx| (0..5).map(move |dy| (dx, dy))) {
        let pixel = image.pixels[((y + dy) * image.width + x + dx) as usize];
        for at in 0..3 {
            sum[at] += u32::from(pixel[at]);
        }
    }
    sum.map(|sum| ((sum + 12) / 25) as u8)
}
