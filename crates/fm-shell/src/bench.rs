//! `fastmedia --bench-thumbs <folder>`: makes all thumbnails of a folder with the engine of the
//! viewer and tells how long each step took. There is no window, and the textures go nowhere. The
//! folder can be the address of one on a server, with the login that the viewer has saved for it.

#[cfg(feature = "video")]
pub mod film;
pub mod start;
pub mod window;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsString;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::ThreadId;
use std::time::{Duration, Instant};
use std::{env, fs, io};

use fm_core::trace::{self, Stage};
use fm_core::{
    Cancel, Demand, DemandMode, GpuLimits, GridSource as _, ListState, Location, MediaKind, Nav,
    PlaceId, SetId, SetSnapshot, Size, SurfaceKey, TextureClass, TextureDesc, ThumbBucket,
    UploadError, UploadLease, Uploader, VPath, ViewId, VisibleRange,
};
use fm_engine::{
    Command, Engine, EngineConfig, Event, FolderView, Memory, ThumbState, is_remote_url,
    system_memory,
};

pub const FLAG: &str = "--bench-thumbs";
const USAGE: &str = "usage: fastmedia --bench-thumbs <folder> [--size 160|320|640] \
    [--threads N] [--limit N] [--runs N] [--no-store] [--json <file>]";
/// Cells on screen. The engine adds a screen below, as in the grid.
const SCREEN: usize = 54;
/// Without any new thumbnail. The engine gives a film 10 seconds.
const PATIENCE: Duration = Duration::from_secs(60);
const VIEW: ViewId = ViewId(1);
/// Names in the lists of the slowest and of the failed files.
const NAMES: usize = 10;
const CANCELLED: &str = "cancelled";

#[derive(Debug, PartialEq)]
struct Options {
    folder: PathBuf,
    bucket: ThumbBucket,
    /// 0 leaves it to the engine.
    threads: usize,
    limit: usize,
    runs: usize,
    store: bool,
    json: Option<PathBuf>,
}

impl Options {
    /// `args` follow the flag.
    fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Self, String> {
        let mut args = args.into_iter();
        let mut folder = None;
        let mut options = Self {
            folder: PathBuf::new(),
            bucket: ThumbBucket::Px320,
            threads: 0,
            limit: usize::MAX,
            runs: 1,
            store: true,
            json: None,
        };
        while let Some(arg) = args.next() {
            let name = arg.to_string_lossy().into_owned();
            let mut value = || args.next().ok_or(format!("{name} needs a value\n{USAGE}"));
            let number = |value: OsString| {
                let number = value.to_str().and_then(|text| text.parse::<usize>().ok());
                let number = number.filter(|number| *number > 0);
                number.ok_or(format!("{name} needs a number above 0"))
            };
            match &*name {
                "--size" => {
                    options.bucket = match number(value()?)? {
                        160 => ThumbBucket::Px160,
                        320 => ThumbBucket::Px320,
                        640 => ThumbBucket::Px640,
                        _ => return Err("--size is 160, 320 or 640".into()),
                    }
                }
                "--threads" => options.threads = number(value()?)?,
                "--limit" => options.limit = number(value()?)?,
                "--runs" => options.runs = number(value()?)?,
                "--json" => options.json = Some(value()?.into()),
                "--no-store" => options.store = false,
                _ if name.starts_with('-') => {
                    return Err(format!("unknown option {name}\n{USAGE}"));
                }
                _ if folder.is_none() => folder = Some(PathBuf::from(arg)),
                _ => return Err(USAGE.into()),
            }
        }
        options.folder = folder.ok_or(USAGE)?;
        Ok(options)
    }
}

/// Runs what the first argument names, or gives `None` when it is no measurement.
pub fn command(args: impl IntoIterator<Item = OsString>) -> Option<Result<(), String>> {
    let mut args = args.into_iter();
    match args.next()?.to_str()? {
        FLAG => Some(run(args)),
        start::FLAG => Some(start::run(args)),
        #[cfg(feature = "video")]
        film::FLAG => Some(film::run(args)),
        window::FLAG => Some(window::run(args)),
        window::PASS => Some(window::pass(args)),
        _ => None,
    }
}

/// Runs the command. `args` follow [`FLAG`].
pub fn run(args: impl IntoIterator<Item = OsString>) -> Result<(), String> {
    let options = Options::parse(args)?;
    let folder = if options.folder.to_str().is_some_and(is_remote_url) {
        options.folder.clone()
    } else {
        std::path::absolute(&options.folder).map_err(|error| error.to_string())?
    };
    let store = env::temp_dir().join(format!("fastmedia-bench-{}", std::process::id()));
    trace::set_workers(options.threads);
    trace::set_on(true);
    let result = measure(&options, &folder, &store);
    trace::set_on(false);
    if store.exists()
        && let Err(error) = fs::remove_dir_all(&store)
    {
        eprintln!("fastmedia: cannot remove {}: {error}", store.display());
    }
    let reports = result?;
    if let Some(file) = &options.json {
        let json = to_json(&options, &folder, &reports);
        fs::write(file, json).map_err(|error| format!("{}: {error}", file.display()))?;
    }
    Ok(())
}

fn measure(options: &Options, folder: &Path, store: &Path) -> Result<Vec<Report>, String> {
    let mut reports = Vec::new();
    for run in 0..options.runs {
        let place = store.join(run.to_string());
        let place = options.store.then_some(&*place);
        let names: &[&str] = if options.store {
            &["cold", "warm"]
        } else {
            &["no store"]
        };
        for name in names {
            let report = pass(name, options, folder, place)?;
            say(&report.to_text())?;
            reports.push(report);
        }
    }
    Ok(reports)
}

fn say(text: &str) -> Result<(), String> {
    fm_platform::attach_console();
    let mut out = io::stdout().lock();
    let said = out.write_all(text.as_bytes()).and_then(|()| out.flush());
    said.map_err(|error| error.to_string())
}

/// Wakes the thread that waits for the engine.
#[derive(Default)]
struct Bell {
    rung: Mutex<bool>,
    waits: Condvar,
}

impl Bell {
    fn ring(&self) {
        *self.rung.lock().unwrap_or_else(PoisonError::into_inner) = true;
        self.waits.notify_one();
    }

    /// Whether it rang in time.
    fn wait(&self) -> bool {
        let rung = self.rung.lock().unwrap_or_else(PoisonError::into_inner);
        let waited = self.waits.wait_timeout_while(rung, PATIENCE, |rung| !*rung);
        let (mut rung, _) = waited.unwrap_or_else(PoisonError::into_inner);
        std::mem::take(&mut *rung)
    }
}

/// One engine from its start to its end, as after a start of the program.
fn pass(
    name: &'static str,
    options: &Options,
    folder: &Path,
    store: Option<&Path>,
) -> Result<Report, String> {
    let bell = Arc::new(Bell::default());
    let config = EngineConfig {
        canvas: Size::new(1920, 1080),
        cache_bytes: None,
    };
    let rings = Arc::clone(&bell);
    let engine = Engine::start(config, Arc::new(move || rings.ring()));
    engine.set_thumb_priority(fm_platform::step_back);
    engine.set_memory_probe(Arc::new(|| match fm_platform::memory_status() {
        Some(status) => Some(Memory {
            total: status.total,
            available: status.available,
        }),
        None => system_memory(),
    }));
    if let Some(store) = store {
        engine.set_thumb_folder(store, u64::MAX);
    }
    #[cfg(feature = "video")]
    engine.set_media_thumbs(Arc::new(crate::media_thumbs::Maker::default()));
    engine.gpu_ready(Arc::new(Nowhere::default()));
    let made = make_all(options, folder, &engine, &bell);
    // The last files are on the screen before their jobs have ended.
    engine.shutdown(Duration::from_secs(5));
    let events = trace::take();
    made.map(|(files, start, took)| Report::new(name, start, took, &files, &events))
}

/// The files, and when and for how long the engine worked on them.
fn make_all(
    options: &Options,
    folder: &Path,
    engine: &Engine,
    bell: &Bell,
) -> Result<(HashSet<String>, Instant, Duration), String> {
    let set = open(folder, engine, bell)?;
    let items: Vec<_> = (0..set.len())
        .filter_map(|at| set.item_at(at))
        .take(options.limit)
        .collect();
    let mut files = HashSet::new();
    for item in &items {
        let is_folder = set.row(*item).is_none_or(|r| r.kind == MediaKind::Folder);
        if let Some(at) = set.store.location(item.slot).filter(|_| !is_folder) {
            files.insert(at.path.to_string_lossy().into_owned());
        }
    }
    if files.is_empty() {
        return Err(format!("{}: no files", folder.display()));
    }
    // Of the listing.
    trace::take();
    let start = Instant::now();
    let (mut first, mut asked) = (0, None);
    loop {
        engine.drain(&mut Vec::new());
        let is_done = |at: usize| engine.thumb(items[at], options.bucket) != ThumbState::Pending;
        while first < items.len() && is_done(first) {
            first += 1;
        }
        if first == items.len() {
            break;
        }
        if asked != Some(first) {
            asked = Some(first);
            let rows = first..(first + SCREEN).min(items.len());
            engine.set_demand(VIEW, demand(&set, rows, options.bucket));
        }
        if !bell.wait() {
            return Err("the engine makes no more thumbnails".into());
        }
    }
    Ok((files, start, start.elapsed()))
}

fn open(folder: &Path, engine: &Engine, bell: &Bell) -> Result<Arc<SetSnapshot>, String> {
    let view = FolderView::default();
    engine.send(match folder.to_str().filter(|url| is_remote_url(url)) {
        Some(url) => Command::OpenUrl {
            url: url.into(),
            view,
            first: None,
        },
        None => Command::OpenFolder {
            at: Location {
                place: PlaceId::LOCAL,
                path: VPath::local(folder),
                member: None,
            },
            view,
            first: None,
        },
    });
    let mut opened: Option<SetId> = None;
    let mut events = Vec::new();
    loop {
        engine.drain(&mut events);
        for event in events.drain(..) {
            match event {
                Event::SetOpened { set, .. } => opened = Some(set),
                Event::OpenFailed { error, .. } => {
                    return Err(format!("{}: {error}", folder.display()));
                }
                _ => {}
            }
        }
        if let Some(set) = opened.and_then(|set| engine.snapshot(set)) {
            match &set.state {
                ListState::Complete => return Ok(set),
                ListState::Partial(error) => {
                    return Err(format!("{}: {error}", folder.display()));
                }
                _ => {}
            }
        }
        if !bell.wait() {
            return Err(format!("{}: the listing takes too long", folder.display()));
        }
    }
}

fn demand(set: &SetSnapshot, items: std::ops::Range<usize>, bucket: ThumbBucket) -> Demand {
    Demand {
        rev: items.start as u64 + 1,
        mode: DemandMode::Browser,
        focus: Default::default(),
        canvas: Size::new(1920, 1080),
        nav: Nav::default(),
        visible: [VisibleRange {
            set: set.id,
            set_rev: set.rev,
            items,
            bucket,
        }]
        .into_iter()
        .collect(),
        media_playing: false,
    }
}

/// Takes the pixels of every thumbnail and drops them.
#[derive(Default)]
struct Nowhere(Arc<Mutex<HashSet<SurfaceKey>>>);

struct Dropped(SurfaceKey, Arc<Mutex<HashSet<SurfaceKey>>>);

impl Uploader for Nowhere {
    fn limits(&self) -> GpuLimits {
        GpuLimits {
            max_side: 8192,
            texture_budget: 1 << 30,
            shared_memory: true,
        }
    }

    fn begin(&self, desc: &TextureDesc) -> Result<Box<dyn UploadLease>, UploadError> {
        Ok(Box::new(Dropped(desc.key, Arc::clone(&self.0))))
    }

    fn resident(&self, key: &SurfaceKey) -> bool {
        let keys = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        keys.contains(key)
    }

    fn retire(&self, _: &[SurfaceKey]) {}

    fn reclassify(&self, _: &SurfaceKey, _: TextureClass) {}
}

impl UploadLease for Dropped {
    fn write(&mut self, _: u32, rows: &[u8], _: &Cancel) -> Result<(), UploadError> {
        std::hint::black_box(rows);
        Ok(())
    }

    fn finish(self: Box<Self>) -> Result<(), UploadError> {
        let mut keys = self.1.lock().unwrap_or_else(PoisonError::into_inner);
        keys.insert(self.0);
        Ok(())
    }
}

/// Milliseconds of several files.
#[derive(Clone, Debug, Default, PartialEq)]
struct Times {
    sorted: Vec<f64>,
}

impl Times {
    fn new(mut times: Vec<f64>) -> Self {
        times.sort_by(f64::total_cmp);
        Self { sorted: times }
    }

    fn at(&self, percent: usize) -> f64 {
        let last = self.sorted.len().saturating_sub(1);
        let place = (last * percent).div_ceil(100);
        self.sorted.get(place).copied().unwrap_or_default()
    }

    fn json(&self) -> String {
        let total: f64 = self.sorted.iter().sum();
        format!(
            "{{\"files\": {}, \"p50\": {:.3}, \"p95\": {:.3}, \"max\": {:.3}, \"total\": {total:.1}}}",
            self.sorted.len(),
            self.at(50),
            self.at(95),
            self.at(100),
        )
    }
}

struct Kind {
    files: usize,
    failed: usize,
    /// Of the media files, not of the store.
    read: u64,
    /// Of the time in which at least one of them was made.
    per_second: f64,
    all: Times,
    /// Time on one thread for each file that went through the step.
    stages: Vec<(Stage, Times)>,
}

struct Report {
    name: &'static str,
    took: Duration,
    /// Until the first, and until a screen of 40 was there.
    first: f64,
    fortieth: Option<f64>,
    /// Thumbnails in work at the same time.
    at_once: usize,
    kinds: BTreeMap<String, Kind>,
    slowest: Vec<(String, f64)>,
    failures: Vec<(String, String)>,
}

fn millis(time: Duration) -> f64 {
    time.as_secs_f64() * 1000.0
}

/// `jpg` for `a/B.JPEG`.
fn kind_of(path: &str) -> String {
    let extension = Path::new(path).extension().unwrap_or_default();
    match extension.to_string_lossy().to_lowercase().as_str() {
        "jpeg" | "jpe" | "jfif" => "jpg".into(),
        "tiff" => "tif".into(),
        other => other.into(),
    }
}

fn name_of(path: &str) -> String {
    let name = Path::new(path).file_name().unwrap_or_default();
    name.to_string_lossy().into_owned()
}

/// Spans of time joined where they overlap.
fn covered(mut spans: Vec<(Instant, Instant)>) -> Duration {
    spans.sort_unstable();
    let mut sum = Duration::ZERO;
    let mut until = None;
    for (start, end) in spans {
        let from = until.map_or(start, |until| start.max(until));
        sum += end.saturating_duration_since(from);
        until = Some(until.map_or(end, |until| end.max(until)));
    }
    sum
}

/// The most spans that hold the same moment.
fn at_once(spans: &[(Instant, Instant)]) -> usize {
    let mut turns: Vec<(Instant, i32)> = Vec::new();
    for (start, end) in spans {
        turns.extend([(*start, 1), (*end, -1)]);
    }
    turns.sort_unstable();
    let (mut now, mut most) = (0, 0);
    for (_, change) in turns {
        now += change;
        most = most.max(now);
    }
    most as usize
}

impl Report {
    fn new(
        name: &'static str,
        start: Instant,
        took: Duration,
        files: &HashSet<String>,
        events: &[trace::Event],
    ) -> Self {
        #[derive(Default)]
        struct File {
            /// One for each job: a look at the start of the file may come first.
            jobs: Vec<(Instant, Instant)>,
            error: Option<String>,
            read: u64,
            stages: BTreeMap<Stage, Duration>,
            thread: Option<ThreadId>,
            helped: Duration,
        }
        impl File {
            fn took(&self) -> Duration {
                self.jobs.iter().map(|(from, until)| *until - *from).sum()
            }
        }
        let mut seen: HashMap<&str, File> = HashMap::new();
        // The thumbnail itself comes last, and tells which thread it was.
        for event in events.iter().rev() {
            let Some(subject) = event.subject.as_deref().filter(|s| files.contains(*s)) else {
                continue;
            };
            let file = seen.entry(subject).or_default();
            if event.stage == Stage::Thumb {
                if event.error.as_deref() == Some(CANCELLED) {
                    continue;
                }
                if file.jobs.is_empty() {
                    file.error.clone_from(&event.error);
                }
                file.jobs.push((event.start, event.start + event.took));
                file.thread = Some(event.thread);
            } else if file.thread.is_some_and(|thread| thread != event.thread) {
                file.helped += event.own;
            }
            if event.stage == Stage::Read {
                file.read += event.bytes;
            }
            if !matches!(event.stage, Stage::StoreOpen | Stage::StoreBytes) {
                *file.stages.entry(event.stage).or_default() += event.own;
            }
        }
        let mut by_kind: BTreeMap<String, Vec<&File>> = BTreeMap::new();
        let (mut slowest, mut failures, mut ready) = (Vec::new(), Vec::new(), Vec::new());
        let mut spans = Vec::new();
        for (path, file) in &mut seen {
            let Some((_, until)) = file.jobs.first().copied() else {
                continue;
            };
            // The thread of the job has only waited for the thread with mpv.
            if let Some(other) = file.stages.get_mut(&Stage::Thumb) {
                *other = other.saturating_sub(file.helped);
            }
            spans.extend(&file.jobs);
            match &file.error {
                Some(error) => failures.push((name_of(path), error.clone())),
                None => ready.push(millis(until.saturating_duration_since(start))),
            }
            slowest.push((name_of(path), millis(file.took())));
        }
        for (path, file) in &seen {
            if !file.jobs.is_empty() {
                by_kind.entry(kind_of(path)).or_default().push(file);
            }
        }
        slowest.sort_by(|a, b| b.1.total_cmp(&a.1));
        slowest.truncate(NAMES);
        failures.sort_unstable();
        let ready = Times::new(ready).sorted;
        let kinds = by_kind.into_iter().map(|(kind, files)| {
            let good: Vec<_> = files.iter().filter(|file| file.error.is_none()).collect();
            let whole: Vec<_> = good.iter().flat_map(|file| file.jobs.clone()).collect();
            let times = good.iter().map(|file| millis(file.took()));
            let stages = Stage::ALL.into_iter().filter_map(|stage| {
                let times = good.iter().filter_map(|file| file.stages.get(&stage));
                let times: Vec<_> = times.map(|took| millis(*took)).collect();
                (!times.is_empty()).then(|| (stage, Times::new(times)))
            });
            let row = Kind {
                files: files.len(),
                failed: files.len() - good.len(),
                read: files.iter().map(|file| file.read).sum(),
                all: Times::new(times.collect()),
                stages: stages.collect(),
                per_second: good.len() as f64 / covered(whole).as_secs_f64().max(1e-9),
            };
            (kind, row)
        });
        Self {
            name,
            took,
            first: ready.first().copied().unwrap_or_default(),
            fortieth: ready.get(39).copied(),
            at_once: at_once(&spans),
            kinds: kinds.collect(),
            slowest,
            failures,
        }
    }

    fn made(&self) -> usize {
        self.kinds
            .values()
            .map(|kind| kind.files - kind.failed)
            .sum()
    }

    fn per_second(&self) -> f64 {
        self.made() as f64 / self.took.as_secs_f64().max(1e-9)
    }

    fn to_text(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(
            out,
            "\n{}: {} thumbnails in {:.2} s, {:.1} per second, {} at once, first after {:.0} ms{}",
            self.name,
            self.made(),
            self.took.as_secs_f64(),
            self.per_second(),
            self.at_once,
            self.first,
            self.fortieth
                .map_or(String::new(), |time| format!(", 40 after {time:.0} ms")),
        );
        let _ = writeln!(
            out,
            "{:<6}{:>6}{:>7}{:>8}{:>9}{:>9}{:>9}{:>10}  median ms of each step",
            "type", "files", "failed", "per s", "ms p50", "ms p95", "ms max", "MB read"
        );
        for (name, kind) in &self.kinds {
            let _ = write!(
                out,
                "{name:<6}{:>6}{:>7}{:>8.1}{:>9.1}{:>9.1}{:>9.1}{:>10.1} ",
                kind.files,
                kind.failed,
                kind.per_second,
                kind.all.at(50),
                kind.all.at(95),
                kind.all.at(100),
                kind.read as f64 / 1e6,
            );
            for (stage, times) in &kind.stages {
                let _ = write!(out, " {} {:.1}", stage.name(), times.at(50));
            }
            out.push('\n');
        }
        out.push_str("slowest:");
        for (name, took) in &self.slowest {
            let _ = write!(out, " {name} {took:.0} ms;");
        }
        out.push('\n');
        for (name, error) in self.failures.iter().take(NAMES) {
            let _ = writeln!(out, "no thumbnail: {name}: {error}");
        }
        if self.failures.len() > NAMES {
            let _ = writeln!(out, "and {} more", self.failures.len() - NAMES);
        }
        out
    }

    fn json(&self) -> String {
        let kinds = self.kinds.iter().map(|(name, kind)| {
            let stages = kind.stages.iter();
            let stages =
                stages.map(|(stage, times)| format!("\"{}\": {}", stage.name(), times.json()));
            format!(
                "{}: {{\"files\": {}, \"failed\": {}, \"per_second\": {:.2}, \"bytes_read\": {}, \
                 \"ms\": {},\n   \"steps_ms\": {{{}}}}}",
                quoted(name),
                kind.files,
                kind.failed,
                kind.per_second,
                kind.read,
                kind.all.json(),
                stages.collect::<Vec<_>>().join(", "),
            )
        });
        let slowest = self.slowest.iter();
        let slowest = slowest.map(|(name, took)| format!("[{}, {took:.1}]", quoted(name)));
        let failures = self.failures.iter();
        let failures = failures.map(|(name, why)| format!("[{}, {}]", quoted(name), quoted(why)));
        format!(
            "{{\"run\": {}, \"thumbnails\": {}, \"seconds\": {:.3}, \"per_second\": {:.2}, \
             \"at_once\": {}, \"first_ms\": {:.1}, \"fortieth_ms\": {},\n  \"types\": {{\n   {}}},\n  \
             \"slowest_ms\": [{}],\n  \"failures\": [{}]}}",
            quoted(self.name),
            self.made(),
            self.took.as_secs_f64(),
            self.per_second(),
            self.at_once,
            self.first,
            self.fortieth
                .map_or("null".into(), |time| format!("{time:.1}")),
            kinds.collect::<Vec<_>>().join(",\n   "),
            slowest.collect::<Vec<_>>().join(", "),
            failures.collect::<Vec<_>>().join(", "),
        )
    }
}

fn to_json(options: &Options, folder: &Path, reports: &[Report]) -> String {
    let runs: Vec<_> = reports.iter().map(Report::json).collect();
    format!(
        "{{\"folder\": {}, \"version\": {}, \"system\": {}, \"logical_cores\": {}, \"size\": {}, \
         \"threads\": {},\n \"runs\": [\n {}]}}\n",
        quoted(&folder.to_string_lossy()),
        quoted(env!("CARGO_PKG_VERSION")),
        quoted(env::consts::OS),
        std::thread::available_parallelism().map_or(0, usize::from),
        options.bucket.edge(),
        options.threads,
        runs.join(",\n "),
    )
}

fn quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for letter in text.chars() {
        match letter {
            '"' | '\\' => out.extend(['\\', letter]),
            letter if u32::from(letter) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", u32::from(letter));
            }
            letter => out.push(letter),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Options, String> {
        Options::parse(args.iter().map(OsString::from))
    }

    #[test]
    fn options_are_checked() {
        let options = parse(&["--size", "640", "photos", "--threads", "4", "--no-store"]).unwrap();
        assert_eq!(options.folder, Path::new("photos"));
        assert_eq!((options.bucket, options.threads), (ThumbBucket::Px640, 4));
        assert!(!options.store);
        assert!(parse(&[]).is_err());
        assert!(parse(&["photos", "--size", "300"]).is_err());
        assert!(parse(&["photos", "--threads", "0"]).is_err());
        assert!(parse(&["photos", "--nope"]).is_err());
    }

    #[test]
    fn time_with_no_work_does_not_count() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let spans = vec![(at(0), at(10)), (at(5), at(20)), (at(50), at(60))];
        assert_eq!(at_once(&spans), 2);
        assert_eq!(covered(spans), Duration::from_millis(30));
        let times = Times::new((1..=100).map(f64::from).collect());
        assert_eq!((times.at(100), times.at(95)), (100.0, 96.0));
    }

    #[test]
    fn a_folder_is_measured_cold_and_warm() {
        let folder = tempfile::tempdir().unwrap();
        for name in ["a.jpg", "c.png"] {
            fs::write(folder.path().join(name), fm_testkit::corpus_bytes(name)).unwrap();
        }
        fs::write(folder.path().join("broken.jpg"), b"\xff\xd8 no picture").unwrap();
        let json = folder.path().join("out.txt");
        let args = [folder.path(), Path::new("--json"), &json];
        run(args.map(OsString::from)).unwrap();
        let json = fs::read_to_string(json).unwrap();
        assert_eq!(json.matches("\"thumbnails\": 2").count(), 2, "{json}");
        assert_eq!(
            json.matches("\"failures\": [[\"broken.jpg\"").count(),
            2,
            "{json}"
        );
        let (cold, warm) = json.split_at(json.find("\"warm\"").unwrap());
        assert!(cold.contains("\"decode\"") && cold.contains("\"store_write\""));
        assert!(warm.contains("\"store_read\"") && !warm.contains("\"color\""));
    }
}
