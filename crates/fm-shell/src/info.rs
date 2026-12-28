//! What the info panel says about the item in focus. What stands in the file or needs a look at
//! every pixel is read on a thread of its own, once the item has rested for a moment, so it never
//! delays a picture.

use std::io::{BufReader, Read, Seek};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use egui::Ui;
use fm_core::{
    Cancel, ColorInfo, FormatId, GridSource as _, ItemId, Location, MediaKind, PixelBuf,
    PixelFormat, Quality, Seekable,
};
use fm_engine::{Engine, ItemView, Servers};
use fm_meta::Exif;
use fm_ui::facts::{Fact, facts, histogram};
use fm_ui::t;
use fm_ui::text::{dimensions, duration, file_size};
use fm_ui::theme::space;

use crate::screen::ScreenCx;
use crate::startup::spawn;
use crate::state::WindowState;
use crate::viewer::Facts;

/// An item that leaves sooner was only passed on the way to another one.
const REST: Duration = Duration::from_millis(100);

type Wake = Arc<dyn Fn() + Send + Sync>;

/// The reader of a window. Its thread starts with the first question and ends with the window.
#[derive(Default)]
pub(crate) struct Info {
    wake: Option<Wake>,
    thread: Option<(Sender<Job>, Receiver<Answer>)>,
    /// The last question.
    asked: Option<Asked>,
    waiting: bool,
    found: Option<(ItemId, Found)>,
    /// Of the last question about a file on a server.
    cancel: Cancel,
}

impl Drop for Info {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

enum File {
    Local(PathBuf),
    Remote(Servers, Location, Cancel),
}

/// An item, and the address of its pixels.
type Asked = (ItemId, Option<usize>);

struct Job {
    asked: Asked,
    /// Only for the first question about an item.
    file: Option<File>,
    pixels: Option<Arc<PixelBuf>>,
}

struct Answer {
    asked: Asked,
    exif: Option<Exif>,
    histogram: Option<Vec<f32>>,
    profile: Option<String>,
}

#[derive(Default)]
struct Found {
    exif: Option<Exif>,
    histogram: Option<Vec<f32>>,
    /// The name inside of an ICC profile.
    profile: Option<String>,
}

impl Info {
    /// Called on the thread of the reader when it has an answer.
    pub fn set_wake(&mut self, wake: impl Fn() + Send + Sync + 'static) {
        self.wake = Some(Arc::new(wake));
    }

    #[cfg(feature = "automation")]
    pub fn is_waiting(&self) -> bool {
        self.waiting
    }

    /// Takes in what the reader has found. Returns true when the panel has to be drawn again.
    pub fn poll(&mut self) -> bool {
        let Some((_, answers)) = &self.thread else {
            return false;
        };
        let mut is_new = false;
        for answer in answers.try_iter() {
            if self.asked != Some(answer.asked) {
                continue;
            }
            self.waiting = false;
            is_new = true;
            let (item, _) = answer.asked;
            if self.found.as_ref().is_none_or(|(known, _)| *known != item) {
                self.found = Some((item, Found::default()));
            }
            if let Some((_, found)) = &mut self.found {
                found.exif = answer.exif.or(found.exif.take());
                found.histogram = answer.histogram;
                found.profile = answer.profile;
            }
        }
        is_new
    }

    /// Asks for the item in focus, which came at `since`. Returns when it wants to be called again.
    pub fn follow(
        &mut self,
        window: InfoCx<'_>,
        (item, since): (ItemId, Instant),
        now: Instant,
    ) -> Option<Instant> {
        let view = window.engine.view(item);
        // Those of the preview would only be counted twice.
        let counts = window.counts && view.quality >= Some(Quality::Fit);
        let pixels = view.pixels.filter(|_| counts);
        let pixels = pixels.map(|pixels| pixels.base);
        let asked = (item, pixels.as_ref().map(|all| Arc::as_ptr(all).addr()));
        // The engine may drop the pixels again, and the answer about them stays right.
        let is_known = |known: Asked| known == asked || known.0 == item && asked.1.is_none();
        if self.asked.is_some_and(is_known) {
            return None;
        }
        if now < since + REST {
            return Some(since + REST);
        }
        let is_first = self.asked.is_none_or(|(known, _)| known != item) || self.waiting;
        let set = window.set.filter(|_| is_first);
        let location = set.and_then(|set| set.store.location(item.slot));
        // Files inside of archives have to wait until the engine lends its sources.
        let location = location.filter(|location| location.member.is_none());
        let is_picture = || {
            let row = window.set.and_then(|set| set.row(item));
            row.is_some_and(|row| row.kind == MediaKind::Image)
        };
        if is_first {
            self.cancel.cancel();
            self.cancel = Cancel::new();
        }
        let file = location.and_then(|at| match at.path.as_local() {
            Some(path) => Some(File::Local(path.to_owned())),
            None => {
                let servers = window.engine.servers();
                is_picture().then(|| File::Remote(servers, at, self.cancel.clone()))
            }
        });
        let wake = self.wake.clone();
        let (jobs, _) = self.thread.get_or_insert_with(|| start(wake));
        self.waiting = jobs
            .send(Job {
                asked,
                file,
                pixels,
            })
            .is_ok();
        self.asked = Some(asked);
        None
    }
}

/// What [`Info::follow`] reads.
#[derive(Clone, Copy)]
pub(crate) struct InfoCx<'a> {
    pub engine: &'a Engine,
    pub set: Option<&'a fm_core::SetSnapshot>,
    /// Also what takes a look at every pixel.
    pub counts: bool,
}

fn start(wake: Option<Wake>) -> (Sender<Job>, Receiver<Answer>) {
    let (jobs, inbox) = channel::<Job>();
    let (outbox, answers) = channel();
    let run = move || {
        while let Ok(mut job) = inbox.recv() {
            // Only the last question still has someone who waits for it.
            while let Ok(newer) = inbox.try_recv() {
                job = newer;
            }
            if outbox.send(read(&job)).is_err() {
                return;
            }
            if let Some(wake) = &wake {
                wake();
            }
        }
    };
    if let Err(error) = std::thread::Builder::new().name("info".into()).spawn(run) {
        tracing::warn!(%error, "the info panel cannot read files");
    }
    (jobs, answers)
}

fn exif(file: impl Read + Seek) -> Option<Exif> {
    let exif = fm_meta::read_exif(&mut BufReader::new(file));
    exif.inspect_err(|error| tracing::debug!(%error, "no EXIF data"))
        .ok()?
}

fn read(job: &Job) -> Answer {
    let exif = job.file.as_ref().and_then(|file| match file {
        File::Local(path) => exif(std::fs::File::open(path).ok()?),
        File::Remote(servers, at, cancel) => {
            let source = servers.read(at, cancel).ok()?;
            exif(Seekable::new(&*source, cancel))
        }
    });
    let pixels = job.pixels.as_deref();
    Answer {
        asked: job.asked,
        exif,
        histogram: pixels.and_then(fm_meta::histogram),
        profile: pixels.and_then(|pixels| match &pixels.color {
            ColorInfo::Icc { profile, .. } => fm_meta::profile_name(profile),
            _ => None,
        }),
    }
}

/// Collects the rows of one group, without those that have no value.
#[derive(Default)]
struct Group(Vec<Fact>);

impl Group {
    fn row(mut self, label: String, value: Option<String>) -> Self {
        let value = value.filter(|value| !value.is_empty());
        self.0.extend(value.map(|value| Fact { label, value }));
        self
    }
}

/// The contents of the panel.
pub(crate) fn show(ui: &mut Ui, cx: &ScreenCx<'_>, item: &ItemView, basics: &Facts) {
    let info = &cx.window.viewer.info;
    let found = info.found.as_ref();
    let found = found.filter(|(known, _)| cx.window.focus == Some(*known));
    let nothing = Found::default();
    let found = found.map_or(&nothing, |(_, found)| found);
    let mut is_first = true;
    let mut gap = |ui: &mut Ui| {
        if !std::mem::take(&mut is_first) {
            ui.add_space(space::S16);
        }
    };
    let (before, after) = groups(cx, item, basics, found);
    for group in before.iter().filter(|group| !group.0.is_empty()) {
        gap(ui);
        facts(ui, &group.0);
    }
    if let Some(counts) = &found.histogram {
        gap(ui);
        histogram(ui, counts, &t!("info-histogram"));
    }
    for group in after.iter().filter(|group| !group.0.is_empty()) {
        gap(ui);
        facts(ui, &group.0);
    }
    let position = found.exif.as_ref().and_then(|exif| exif.position);
    if let Some([north, east]) = position {
        gap(ui);
        if ui.link(t!("info-map")).clicked() {
            open_map(map(north, east));
        }
    }
}

/// The page of a map with a mark at this place.
fn map(north: f64, east: f64) -> String {
    format!(
        "https://www.openstreetmap.org/?mlat={north:.6}&mlon={east:.6}#map=15/{north:.6}/{east:.6}"
    )
}

fn open_map(address: String) {
    // The system can take a while.
    let started = spawn("map", move || {
        if let Err(error) = fm_platform::open_with::open_page(&address) {
            tracing::warn!(%error, "cannot open the map");
        }
    });
    if let Err(error) = started {
        tracing::warn!(%error, "cannot open the map");
    }
}

/// Those above the histogram and those below it.
fn groups(
    cx: &ScreenCx<'_>,
    item: &ItemView,
    basics: &Facts,
    found: &Found,
) -> (Vec<Group>, Vec<Group>) {
    let set = cx.window.set.and_then(|set| cx.engine.snapshot(set));
    let row = set.as_ref().zip(cx.window.focus);
    let row = row.and_then(|(set, focus)| set.row(focus));
    let kind = row.as_ref().map(|row| row.kind);
    let changed = row.and_then(|row| row.mtime_ns);
    let changed = changed.and_then(|ns| fm_platform::local_time(ns.div_euclid(1_000_000_000)));
    let format = item.format.or_else(|| FormatId::from_name(&basics.name));
    let file = Group::default()
        .row(t!("info-name"), Some(basics.name.clone()))
        .row(t!("info-folder"), Some(basics.folder.clone()))
        .row(t!("info-size"), basics.bytes.map(file_size))
        .row(t!("info-modified"), changed.map(date))
        .row(t!("info-format"), format.map(format_name));
    match kind {
        Some(MediaKind::Video | MediaKind::Audio) => {
            let mut groups = vec![file];
            groups.extend(streams(cx.window, basics));
            (groups, Vec::new())
        }
        Some(MediaKind::Model | MediaKind::Splat) => (vec![file, model(cx.window)], Vec::new()),
        _ => {
            let picture = picture(item, basics, found);
            let photo = found.exif.as_ref();
            let (camera, text, place) = photo.map(photo_groups).unwrap_or_default();
            (vec![file, picture, camera], vec![place, text])
        }
    }
}

fn picture(item: &ItemView, basics: &Facts, found: &Found) -> Group {
    let size = basics.size.map(|size| {
        let millions = f64::from(size.width) * f64::from(size.height) / 1e6;
        let size = dimensions(size.width, size.height);
        if millions < 0.1 {
            return size;
        }
        t!(
            "info-megapixels",
            size = size,
            count = format!("{millions:.1}")
        )
    });
    let pixels = item.pixels.as_ref().map(|pixels| &*pixels.base);
    let depth = pixels.and_then(|pixels| match pixels.format {
        PixelFormat::Rgba8 | PixelFormat::Gray8 => Some("8"),
        PixelFormat::Rgb10A2 => Some("10"),
        PixelFormat::Rgba16 | PixelFormat::Gray16 | PixelFormat::Rgba16F => Some("16"),
        PixelFormat::GrayF32 => Some("32"),
        _ => None,
    });
    let profile = pixels.map(|pixels| match &pixels.color {
        ColorInfo::Srgb if pixels.color_assumed => t!("info-assumed-srgb"),
        ColorInfo::Srgb => "sRGB".into(),
        ColorInfo::DisplayP3 => "Display P3".into(),
        ColorInfo::Icc { .. } => found.profile.clone().unwrap_or_else(|| "ICC".into()),
        ColorInfo::Cicp { primaries: 1, .. } => "Rec. 709".into(),
        ColorInfo::Cicp { primaries: 9, .. } => "Rec. 2020".into(),
        ColorInfo::Cicp { primaries: 12, .. } => "Display P3".into(),
        ColorInfo::Cicp {
            primaries,
            transfer,
            ..
        } => format!("CICP {primaries}/{transfer}"),
    });
    Group::default()
        .row(t!("info-dimensions"), size)
        .row(
            t!("info-depth"),
            depth.map(|bits| t!("info-bits", count = bits)),
        )
        .row(t!("info-profile"), profile)
}

/// Shutter and aperture, as on a camera.
fn exposure(exif: &Exif) -> [Option<String>; 2] {
    let shutter = exif.exposure.map(|seconds| {
        let time = if seconds < 0.3 {
            format!("1/{:.0}", 1.0 / seconds)
        } else {
            short(seconds)
        };
        t!("info-seconds", time = time)
    });
    let aperture = exif.aperture.map(|number| format!("f/{}", short(number)));
    [shutter, aperture]
}

/// For the status line: when a picture was taken, or the file changed, and how it was exposed.
pub(crate) fn status(window: &WindowState, engine: &Engine) -> Vec<String> {
    let found = window.viewer.info.found.as_ref();
    let found = found.filter(|(known, _)| window.focus == Some(*known));
    let exif = found.and_then(|(_, found)| found.exif.as_ref());
    let set = window.set.and_then(|set| engine.snapshot(set));
    let row = set.as_ref().zip(window.focus);
    let changed = row.and_then(|(set, focus)| set.row(focus)?.mtime_ns);
    let changed = changed.and_then(|ns| fm_platform::local_time(ns.div_euclid(1_000_000_000)));
    status_of(exif, changed)
}

fn status_of(exif: Option<&Exif>, changed: Option<[u32; 6]>) -> Vec<String> {
    let time = exif.and_then(|exif| exif.taken).or(changed).map(date);
    let iso = exif.and_then(|exif| exif.iso);
    let iso = iso.map(|iso| format!("ISO {iso}"));
    let parts = exif.map(exposure).into_iter().flatten().chain([iso]);
    let parts: Vec<String> = parts.flatten().collect();
    time.into_iter()
        .chain((!parts.is_empty()).then(|| parts.join("  ")))
        .collect()
}

/// Camera, texts and place.
fn photo_groups(exif: &Exif) -> (Group, Group, Group) {
    // Most models begin with the name of the maker.
    let camera = match (&exif.make, &exif.model) {
        (Some(make), Some(model)) if !model.starts_with(make.as_str()) => {
            Some(format!("{make} {model}"))
        }
        (make, model) => model.clone().or_else(|| make.clone()),
    };
    let [shutter, aperture] = exposure(exif);
    let focal = exif.focal_length.map(|length| {
        let length = short(length);
        match exif.focal_length_35 {
            Some(film) if film.to_string() != length => t!(
                "info-focal-lengths",
                length = length,
                film = film.to_string()
            ),
            _ => t!("info-focal-length", length = length),
        }
    });
    let bias = exif.bias.filter(|bias| bias.abs() > 0.05);
    let shot = Group::default()
        .row(t!("info-camera"), camera)
        .row(t!("info-lens"), exif.lens.clone())
        .row(t!("info-focal"), focal)
        .row(t!("info-aperture"), aperture)
        .row(t!("info-shutter"), shutter)
        .row(t!("info-iso"), exif.iso.map(|iso| iso.to_string()))
        .row(
            t!("info-bias"),
            bias.map(|bias| t!("info-ev", value = format!("{bias:+.1}"))),
        )
        .row(t!("info-taken"), exif.taken.map(date));
    let text = Group::default()
        .row(t!("info-description"), exif.description.clone())
        .row(t!("info-author"), exif.artist.clone())
        .row(t!("info-copyright"), exif.copyright.clone())
        .row(t!("info-software"), exif.software.clone());
    let place = exif.position.map(|[north, east]| {
        // Six digits are about 10 cm.
        format!("{north:.6}, {east:.6}")
    });
    let height = exif.altitude.map(|metres| {
        let metres = format!("{metres:.0}");
        t!("info-metres", value = metres)
    });
    let place = Group::default()
        .row(t!("info-coordinates"), place)
        .row(t!("info-altitude"), height);
    (shot, text, place)
}

#[cfg(feature = "video")]
fn streams(window: &WindowState, basics: &Facts) -> Vec<Group> {
    use fm_video::FramePath;

    let Some(playback) = window.viewer.film.playback() else {
        return Vec::new();
    };
    let length = playback.duration;
    // Of the whole file, since the rate at this moment changes all the time.
    let rate = length.zip(basics.bytes).and_then(|(length, bytes)| {
        let rate = bytes as f64 * 8.0 / length.as_secs_f64() / 1000.0;
        (rate.is_finite() && rate >= 1.0).then(|| t!("info-kbit", value = format!("{rate:.0}")))
    });
    let about = &playback.about;
    let size = playback.size.map(|size| {
        let [width, height] = size;
        dimensions(width, height)
    });
    let mut groups = vec![
        Group::default()
            .row(t!("info-title-tag"), about.title.clone())
            .row(t!("info-artist"), about.artist.clone())
            .row(t!("info-album"), about.album.clone()),
        Group::default()
            .row(t!("info-duration"), length.map(duration))
            .row(t!("info-dimensions"), size)
            .row(t!("info-bitrate"), rate),
    ];
    groups.extend(about.streams.iter().map(|stream| {
        let label = if stream.is_sound {
            t!("info-sound")
        } else {
            t!("info-video")
        };
        let frames = stream.frame_rate.map(|rate| {
            let rate = format!("{rate:.3}");
            let rate = rate.trim_end_matches('0').trim_end_matches('.');
            t!("info-fps", value = rate)
        });
        let sample = stream.sample_rate.map(|rate| {
            let rate = short(rate as f64 / 1000.0);
            t!("info-khz", value = rate)
        });
        Group::default()
            .row(label, stream.codec.clone())
            .row(t!("info-frame-rate"), frames)
            .row(t!("info-sample-rate"), sample)
            .row(
                t!("info-channels"),
                stream.channels.map(|count| count.to_string()),
            )
    }));
    if about.streams.iter().any(|stream| !stream.is_sound) {
        let decoder = playback.watched.get("hwdec-current").map(|name| {
            if name == "no" {
                t!("info-decoder-cpu")
            } else {
                t!("info-decoder-gpu", name = name.as_str())
            }
        });
        let dropped = playback.watched.get("frame-drop-count").cloned();
        let frames = match playback.frames {
            FramePath::Gpu => t!("info-frames-gpu"),
            FramePath::Memory => t!("info-frames-memory"),
        };
        groups.push(
            Group::default()
                .row(t!("info-decoder"), decoder)
                .row(t!("info-frames"), Some(frames))
                .row(t!("info-dropped"), dropped),
        );
    }
    groups
}

#[cfg(not(feature = "video"))]
fn streams(_: &WindowState, _: &Facts) -> Vec<Group> {
    Vec::new()
}

#[cfg(feature = "model3d")]
fn model(window: &WindowState) -> Group {
    let Some([triangles, vertices, meshes, textures]) = window.viewer.model.counts() else {
        return Group::default();
    };
    Group::default()
        .row(t!("info-triangles"), Some(triangles))
        .row(t!("info-vertices"), Some(vertices))
        .row(t!("info-meshes"), Some(meshes))
        .row(t!("info-textures"), Some(textures))
        .row(t!("info-dimensions"), window.viewer.model.size())
}

#[cfg(not(feature = "model3d"))]
fn model(_: &WindowState) -> Group {
    Group::default()
}

pub(crate) fn date(time: [u32; 6]) -> String {
    const SYSTEM: usize = 0;
    if fm_core::tune::DATES.choice() == SYSTEM
        && let Some(text) = fm_platform::date_text(time)
    {
        return text;
    }
    let [year, month, day, hour, minute, _] = time;
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}")
}

/// One decimal, and none for whole numbers.
fn short(value: f64) -> String {
    let text = format!("{value:.1}");
    text.strip_suffix(".0").map(str::to_owned).unwrap_or(text)
}

/// `JPEG`, but `WebP`.
fn format_name(format: FormatId) -> String {
    let name = format!("{format:?}");
    let is_short = name.len() <= 4 && !name.chars().skip(1).any(char::is_uppercase);
    if is_short { name.to_uppercase() } else { name }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_status_line_says_when_and_how_a_picture_was_taken() {
        let changed = Some([2026, 1, 2, 3, 4, 0]);
        assert_eq!(status_of(None, None), [""; 0]);
        assert_eq!(status_of(None, changed).len(), 1);
        let exif = Exif {
            taken: Some([2025, 3, 14, 18, 22, 5]),
            exposure: Some(0.004),
            aperture: Some(2.8),
            iso: Some(400),
            ..Exif::default()
        };
        let parts = status_of(Some(&exif), changed);
        assert_eq!(parts[0], date([2025, 3, 14, 18, 22, 5]));
        assert!(parts[1].starts_with("1/250") && parts[1].ends_with("f/2.8  ISO 400"));
    }
}
