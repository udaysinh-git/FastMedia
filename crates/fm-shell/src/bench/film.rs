//! `fastmedia --bench-film <file>`: plays a film for ten seconds on each way that its frames can
//! take, and tells which one it was, how many frames were dropped or late, and what they cost. There
//! is no window. Each frame is drawn into a texture as it would be on screen, and the sound goes
//! nowhere.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use fm_gpu::{DisplayTransform, GpuContext, GpuOptions, Rect, SDR_FORMAT, ShaderLibrary, wgpu};
use fm_scene::{Compositor, Filter, Media, MediaQuad, Scene, SurfaceFrame};
use fm_video::{FramePath, FrameReport, Frames, Options as PlayerOptions, Playback, Player, Stage};

use super::{millis, say};

pub const FLAG: &str = "--bench-film";
const USAGE: &str = "usage: fastmedia --bench-film <file> [--way both|gpu|memory] [--seconds N] \
    [--size WxH]";
/// Until the first frame.
const PATIENCE: Duration = Duration::from_secs(30);
const TICK: Duration = Duration::from_millis(5);
const DROPPED: [&str; 2] = ["frame-drop-count", "decoder-frame-drop-count"];
const LATE: &str = "vo-delayed-frame-count";
const DECODER: &str = "hwdec-current";
const RATE: &str = "container-fps";
const FORMAT: &str = "video-params/pixelformat";
const CURVE: &str = "video-params/gamma";

#[derive(Debug, PartialEq)]
struct Options {
    file: PathBuf,
    ways: Vec<Frames>,
    seconds: u64,
    /// The size of the film without it.
    size: Option<[u32; 2]>,
}

impl Options {
    /// `args` follow the flag.
    fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Self, String> {
        let mut args = args.into_iter();
        let mut file = None;
        let mut options = Self {
            file: PathBuf::new(),
            ways: vec![Frames::Gpu, Frames::Memory],
            seconds: 10,
            size: None,
        };
        while let Some(arg) = args.next() {
            let name = arg.to_string_lossy().into_owned();
            let mut value = || {
                let value = args.next().ok_or(format!("{name} needs a value\n{USAGE}"));
                value.map(|value| value.to_string_lossy().into_owned())
            };
            match &*name {
                "--way" => {
                    options.ways = match &*value()? {
                        "both" => vec![Frames::Gpu, Frames::Memory],
                        "gpu" => vec![Frames::Gpu],
                        "memory" => vec![Frames::Memory],
                        _ => return Err("--way is both, gpu or memory".into()),
                    }
                }
                "--seconds" => {
                    let number = value()?.parse().ok().filter(|number| *number > 0);
                    options.seconds = number.ok_or("--seconds needs a number above 0")?;
                }
                "--size" => {
                    let text = value()?;
                    let sides = text.split_once('x').and_then(|(width, height)| {
                        let sides = [width.parse().ok()?, height.parse().ok()?];
                        (!sides.contains(&0)).then_some(sides)
                    });
                    options.size = Some(sides.ok_or("--size is like 3840x2160")?);
                }
                _ if name.starts_with("--") => {
                    return Err(format!("unknown option {name}\n{USAGE}"));
                }
                _ if file.is_none() => file = Some(PathBuf::from(arg)),
                _ => return Err(USAGE.into()),
            }
        }
        options.file = file.ok_or(USAGE)?;
        Ok(options)
    }
}

/// Runs the command. `args` follow [`FLAG`].
pub fn run(args: impl IntoIterator<Item = OsString>) -> Result<(), String> {
    let mut options = Options::parse(args)?;
    options.file = std::path::absolute(&options.file).map_err(|error| error.to_string())?;
    if !options.file.is_file() {
        return Err(format!("{}: no such file", options.file.display()));
    }
    let gpu = GpuContext::open(&GpuOptions::default()).map_err(|error| error.to_string())?;
    say(&format!("GPU: {}\n", gpu.caps))?;
    for way in &options.ways {
        let measured = measure(&options, &gpu, *way)?;
        say(&measured.to_text())?;
    }
    Ok(())
}

struct Measured {
    asked: Frames,
    size: [u32; 2],
    report: FrameReport,
    /// For the whole process.
    cpu: Option<Duration>,
    took: Duration,
    /// Gaps between two frames that were longer than one and a half of them.
    gaps: u64,
    longest_gap: Duration,
    before: Counters,
    after: Counters,
    facts: Playback,
}

/// What mpv has counted.
#[derive(Clone, Copy, Debug, Default)]
struct Counters {
    dropped: [u64; 2],
    late: u64,
}

impl Counters {
    fn of(watched: &BTreeMap<String, String>) -> Self {
        let count = |name: &str| {
            let text = watched.get(name).map_or("", String::as_str);
            text.parse().unwrap_or(0)
        };
        Self {
            dropped: DROPPED.map(count),
            late: count(LATE),
        }
    }
}

/// Draws frames as the window does.
struct Screen {
    compositor: Compositor,
    target: wgpu::TextureView,
    size: [u32; 2],
}

impl Screen {
    fn new(gpu: &GpuContext, [width, height]: [u32; 2]) -> Result<Self, String> {
        let mut shaders = ShaderLibrary::new();
        fm_scene::add_shaders(&mut shaders);
        let compositor = Compositor::new(gpu, &shaders, SDR_FORMAT);
        let target = gpu.checked(|| {
            gpu.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("bench target"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: SDR_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            })
        });
        let target = target.map_err(|error| error.to_string())?;
        Ok(Self {
            compositor: compositor.map_err(|error| error.to_string())?,
            target: target.create_view(&wgpu::TextureViewDescriptor::default()),
            size: [width, height],
        })
    }

    fn draw(&mut self, gpu: &GpuContext, frame: SurfaceFrame) {
        let [width, height] = self.size.map(|side| side as f32);
        let filter = if frame.size == self.size {
            Filter::Exact
        } else {
            Filter::Smooth
        };
        let quad = MediaQuad {
            filter,
            ..MediaQuad::new(frame, Rect::new(0.0, 0.0, width, height))
        };
        let scene = Scene {
            canvas: [0; 3],
            browser: false,
            scrim: 0.0,
            media: Media::Flight(&quad),
            chrome: false,
        };
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        let display = DisplayTransform::SRGB;
        self.compositor
            .render(gpu, &mut encoder, &self.target, &display, &scene);
        gpu.queue.submit([encoder.finish()]);
    }
}

fn wait_until(
    player: &Player,
    woken: &Receiver<()>,
    what: &str,
    done: impl Fn(&Playback) -> bool,
) -> Result<Playback, String> {
    let start = Instant::now();
    loop {
        let now = player.playback();
        if let Stage::Failed(reason) = &now.stage {
            return Err(reason.to_string());
        }
        if done(&now) {
            return Ok(now);
        }
        if start.elapsed() > PATIENCE {
            return Err(format!("{what} does not come"));
        }
        let _ = woken.recv_timeout(TICK);
    }
}

fn measure(options: &Options, gpu: &GpuContext, way: Frames) -> Result<Measured, String> {
    let (sender, woken) = channel();
    let wake = Arc::new(move || {
        let _ = sender.send(());
    });
    let own = [("ao", "null"), ("loop-file", "inf")];
    let player_options = PlayerOptions {
        mpv: own.map(|(name, value)| (name.into(), value.into())).into(),
        watch: [DROPPED[0], DROPPED[1], LATE, DECODER, RATE, FORMAT, CURVE].into(),
    };
    let player = Player::new(player_options, wake).map_err(|error| error.to_string())?;
    player.set_frames(way);
    player.set_gpu(gpu);
    player.load(&options.file);
    let opened = wait_until(&player, &woken, "the size of the film", |now| {
        now.stage == Stage::Ready && now.size.is_some()
    })?;
    let most = gpu.caps.max_texture_2d;
    let size = options.size.or(opened.size).unwrap_or([1920, 1080]);
    let size = size.map(|side| side.min(most));
    player.set_output(gpu, size);
    let mut screen = Screen::new(gpu, size)?;
    // Shaders are compiled and buffers filled with the first frames.
    wait_until(&player, &woken, "the first frames", |_| {
        player.report().drawn >= 10
    })?;

    let watched = |playback: &Playback| Counters::of(&playback.watched);
    let before = watched(&player.playback());
    let (report, cpu) = (player.report(), fm_platform::cpu_time());
    let rate = opened.watched.get(RATE).and_then(|rate| rate.parse().ok());
    let one = Duration::from_secs_f64(1.0 / rate.filter(|rate| *rate > 1.0).unwrap_or(24.0));
    let start = Instant::now();
    let (mut seen, mut last) = (0, start);
    let (mut gaps, mut longest_gap) = (0, Duration::ZERO);
    let mut shown = [0; 2];
    while start.elapsed() < Duration::from_secs(options.seconds) {
        let _ = woken.recv_timeout(TICK);
        let Some(frame) = player.frame().filter(|frame| frame.revision != seen) else {
            continue;
        };
        let now = Instant::now();
        let gap = now - last;
        if seen > 0 {
            longest_gap = longest_gap.max(gap);
            gaps += u64::from(gap > one.mul_f64(1.5));
        }
        (seen, last, shown) = (frame.revision, now, frame.size);
        screen.draw(gpu, frame);
        let _ = gpu.device.poll(wgpu::PollType::Poll);
    }
    let took = start.elapsed();
    let facts = player.playback();
    let mut after = player.report();
    // A change of the way in between starts them again.
    if after.path == report.path && after.drawn >= report.drawn {
        after.drawn -= report.drawn;
        after.picture -= report.picture;
        after.hand_over -= report.hand_over;
    }
    Ok(Measured {
        asked: way,
        size: shown,
        report: after,
        cpu: fm_platform::cpu_time()
            .zip(cpu)
            .map(|(after, before)| after.saturating_sub(before)),
        took,
        gaps,
        longest_gap,
        before,
        after: watched(&facts),
        facts,
    })
}

impl Measured {
    fn to_text(&self) -> String {
        let fact = |name: &str| self.facts.watched.get(name).map_or("?", String::as_str);
        let since = |of: fn(&Counters) -> u64| of(&self.after).saturating_sub(of(&self.before));
        let report = &self.report;
        let each = |time: Duration| millis(time) / report.drawn.max(1) as f64;
        let way = match report.path {
            FramePath::Gpu => "over the GPU",
            FramePath::Memory => "through main memory",
        };
        let fell_back = self.asked == Frames::Gpu && report.path == FramePath::Memory;
        let is_hdr = matches!(fact(CURVE), "pq" | "hlg");
        let [width, height] = self.size;
        let mut text = String::new();
        let _ = writeln!(
            text,
            "\nway of the frames   {way}{}",
            if fell_back {
                ", since the GPU refused it"
            } else {
                ""
            }
        );
        let _ = writeln!(
            text,
            "film                {} {}, {} fps, decoder {}",
            fact(FORMAT),
            fact(CURVE),
            fact(RATE),
            fact(DECODER)
        );
        if is_hdr && report.path == FramePath::Gpu {
            text.push_str("                    in the app only with \"Also for HDR videos\" on\n");
        }
        let _ = writeln!(
            text,
            "frames              {} of {width} x {height} in {:.1} s",
            report.drawn,
            self.took.as_secs_f64()
        );
        let _ = writeln!(
            text,
            "dropped             {} before drawing, {} in the decoder",
            since(|count| count.dropped[0]),
            since(|count| count.dropped[1])
        );
        let _ = writeln!(
            text,
            "late                {} by mpv, {} gaps, the longest of {:.1} ms",
            since(|count| count.late),
            self.gaps,
            millis(self.longest_gap)
        );
        match self.cpu {
            Some(cpu) => {
                let part = cpu.as_secs_f64() / self.took.as_secs_f64() * 100.0;
                let _ = writeln!(
                    text,
                    "processor time      {:.2} s, {part:.0}% of one core",
                    cpu.as_secs_f64()
                );
            }
            None => text.push_str("processor time      unknown\n"),
        }
        let name = match report.path {
            FramePath::Gpu => "wait for the GPU",
            FramePath::Memory => "upload",
        };
        let _ = writeln!(
            text,
            "each frame          {:.2} ms to draw, {:.2} ms {name}, {:.1} ms at most",
            each(report.picture),
            each(report.hand_over),
            millis(report.longest)
        );
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Options, String> {
        Options::parse(args.iter().map(OsString::from))
    }

    #[test]
    fn options_are_read() {
        let options = parse(&[
            "--way",
            "gpu",
            "a.mkv",
            "--seconds",
            "3",
            "--size",
            "640x360",
        ]);
        let expected = Options {
            file: "a.mkv".into(),
            ways: vec![Frames::Gpu],
            seconds: 3,
            size: Some([640, 360]),
        };
        assert_eq!(options, Ok(expected));
        assert_eq!(parse(&["a.mkv"]).unwrap().seconds, 10);
        for wrong in [
            &["--way", "gpu"][..],
            &["a", "b"],
            &["a", "--size", "0x3"],
            &["a", "--way", "x"],
            &["a", "--no"],
        ] {
            assert!(parse(wrong).is_err(), "{wrong:?}");
        }
    }

    #[test]
    fn a_clip_is_measured() {
        let Some(gpu) = fm_gpu_test::headless() else {
            return;
        };
        let clip = concat!(env!("CARGO_MANIFEST_DIR"), "/../fm-video/tests/clip.mp4");
        let options = parse(&[clip, "--seconds", "1"]).unwrap();
        for way in [Frames::Gpu, Frames::Memory] {
            let measured = match measure(&options, &gpu, way) {
                Ok(measured) => measured,
                Err(error) if error.contains("was not found") => {
                    let required = std::env::var("FM_VIDEO_TESTS").is_ok_and(|v| v == "required");
                    assert!(!required, "{error}");
                    return;
                }
                Err(error) => panic!("{error}"),
            };
            let text = measured.to_text();
            eprintln!("{text}");
            assert!(measured.report.drawn > 0, "{text}");
            assert_eq!(measured.size, [320, 180]);
            if way == Frames::Memory || !cfg!(windows) {
                assert_eq!(measured.report.path, FramePath::Memory);
            }
        }
    }
}
