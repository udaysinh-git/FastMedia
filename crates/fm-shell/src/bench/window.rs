//! `fastmedia --bench-window <folder>`: opens the folder in a real window and tells how long it
//! takes until every cell on screen has its picture. A thread sends the same commands as a user.
//!
//! Each pass is a process of its own, since a store that is warm belongs to a program that has
//! just started. With `--ahead` the folder above is opened first, and the folder itself when its
//! thumbnails were made in the background.

use std::collections::HashSet;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};
use std::{env, fs};

use fm_core::trace::{self, Stage};
use fm_core::{Demand, SetId, SurfaceKey};
use fm_engine::{Engine, ThumbState};
use fm_platform::PlatformEvent;

use super::{Times, covered, millis, quoted, say};
use crate::event_loop::{Counters, Options, Shell};
use crate::screen::ScreenOut;
use crate::startup::{Mailbox, Message, Startup};

pub const FLAG: &str = "--bench-window";
/// One pass, started by the program itself.
pub const PASS: &str = "--bench-window-pass";
const USAGE: &str = "usage: fastmedia --bench-window <folder> [--ahead] [--runs N] [--json <file>]";
const PATIENCE: Duration = Duration::from_secs(120);
/// For a whole pass. A window that hangs is ended after that.
const MOST: Duration = Duration::from_secs(240);
/// For the thumbnails that are made ahead.
const AHEAD: Duration = Duration::from_secs(200);
/// What is measured is kept when the window does not close in this time.
const CLOSE: Duration = Duration::from_secs(15);
/// The window is at rest after this time without a frame.
const QUIET: Duration = Duration::from_secs(1);
const LOOK_AGAIN: Duration = Duration::from_millis(1);
/// Rows of the grid in the scroll, one for each refresh.
const ROWS: usize = 180;

/// What one frame has shown.
#[derive(Clone, Copy, Debug)]
struct Seen {
    at: Instant,
    set: Option<SetId>,
    cells: usize,
    /// Cells with a picture, however small.
    pictures: usize,
    /// Cells whose thumbnail is still being made or not on the GPU.
    pending: usize,
    failed: usize,
    /// Until thumbnails were copied, until the layout, the submit and the present were done.
    steps: [Duration; 4],
    refresh: Duration,
}

impl Seen {
    fn is_complete(&self) -> bool {
        self.cells > 0 && self.pending == 0
    }

    fn work(&self) -> Duration {
        self.steps[3]
    }

    /// Each step by itself.
    fn steps_json(&self) -> String {
        let [copy, layout, submit, present] = self.steps.map(millis);
        format!(
            "{{\"copy\": {copy:.1}, \"layout\": {:.1}, \"submit\": {:.1}, \"present\": {:.1}}}",
            layout - copy,
            submit - layout,
            present - submit,
        )
    }
}

/// What the pass does now, for the case that it hangs.
static STEP: Mutex<&str> = Mutex::new("start");
static SEEN: Mutex<Vec<Seen>> = Mutex::new(Vec::new());

/// After the present of each frame, while something is measured.
pub(crate) fn presented(
    engine: &Engine,
    demand: Option<&Demand>,
    out: &ScreenOut,
    steps: [Duration; 4],
    refresh: Duration,
) {
    let at = Instant::now();
    let cells = &out.regions.cells;
    let set = cells.first().map(|(item, _)| item.set);
    let range = demand.and_then(|demand| demand.visible.first());
    let range = range.filter(|range| Some(range.set) == set);
    let states = cells.iter().map(|(item, _)| match range {
        Some(range) => engine.thumb(*item, range.bucket),
        None => ThumbState::Pending,
    });
    let drawn: HashSet<SurfaceKey> = out.thumbs.iter().map(|(key, ..)| *key).collect();
    let (mut pending, mut failed) = (0, 0);
    for state in states {
        match state {
            // It may have been copied after the layout, or not at all.
            ThumbState::Ready(key) => pending += usize::from(!drawn.contains(&key)),
            ThumbState::Pending => pending += 1,
            ThumbState::Failed => failed += 1,
        }
    }
    let seen = Seen {
        at,
        set,
        cells: cells.len(),
        pictures: out.thumbs.len(),
        pending,
        failed,
        steps,
        refresh,
    };
    SEEN.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(seen);
}

fn step(name: &'static str) {
    *STEP.lock().unwrap_or_else(PoisonError::into_inner) = name;
}

fn end_when_it_hangs() {
    thread::sleep(MOST);
    let step = *STEP.lock().unwrap_or_else(PoisonError::into_inner);
    let last = seen().last().map(|seen| (seen.at.elapsed(), *seen));
    eprintln!("fastmedia: the window hangs at: {step}. Last frame: {last:?}");
    std::process::exit(1);
}

fn seen() -> Vec<Seen> {
    SEEN.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

/// Runs the command. `args` follow [`FLAG`].
pub fn run(args: impl IntoIterator<Item = OsString>) -> Result<(), String> {
    let (mut folder, mut runs, mut json) = (None, 1, None);
    let mut names: &[&str] = &["cold", "warm"];
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg == "--runs" {
            let number = args.next().and_then(|text| text.to_str()?.parse().ok());
            runs = number.filter(|runs| *runs > 0).ok_or(USAGE)?;
        } else if arg == "--ahead" {
            names = &["ahead"];
        } else if arg == "--json" {
            json = Some(PathBuf::from(args.next().ok_or(USAGE)?));
        } else if folder.is_none() && !arg.as_encoded_bytes().starts_with(b"-") {
            folder = Some(PathBuf::from(arg));
        } else {
            return Err(USAGE.into());
        }
    }
    let folder = std::path::absolute(folder.ok_or(USAGE)?).map_err(|error| error.to_string())?;
    let place = env::temp_dir().join(format!("fastmedia-bench-{}", std::process::id()));
    let result = passes(&folder, &place, names, runs);
    if let Err(error) = fs::remove_dir_all(&place) {
        eprintln!("fastmedia: cannot remove {}: {error}", place.display());
    }
    let passes = result?;
    if let Some(file) = json {
        let text = format!(
            "{{\"folder\": {}, \"system\": {}, \"passes\": [\n {}]}}\n",
            quoted(&folder.to_string_lossy()),
            quoted(env::consts::OS),
            passes.join(",\n "),
        );
        fs::write(&file, text).map_err(|error| format!("{}: {error}", file.display()))?;
    }
    Ok(())
}

fn passes(folder: &Path, place: &Path, names: &[&str], runs: usize) -> Result<Vec<String>, String> {
    let failed = |error: std::io::Error| error.to_string();
    let program = env::current_exe().map_err(failed)?;
    let (empty, report) = (place.join("empty"), place.join("report.json"));
    fs::create_dir_all(&empty).map_err(failed)?;
    let mut passes = Vec::new();
    for run in 0..runs {
        let data = place.join(format!("data-{run}"));
        for name in names {
            let mut command = Command::new(&program);
            command.args([PASS, name]);
            command.args([folder, &empty, &data, &report]);
            let status = command.status().map_err(failed)?;
            if !status.success() {
                return Err(format!("the {name} pass has failed: {status}"));
            }
            passes.push(fs::read_to_string(&report).map_err(failed)?);
        }
    }
    Ok(passes)
}

/// One pass. `args` follow [`PASS`].
pub fn pass(args: impl IntoIterator<Item = OsString>) -> Result<(), String> {
    let args: Vec<_> = args.into_iter().collect();
    let [name, folder, empty, data, report] = &args[..] else {
        return Err(USAGE.into());
    };
    let error = |error: crate::ShellError| error.to_string();
    let mut startup = Startup::new(vec![empty.into()], false).map_err(error)?;
    startup.set_data_dir(Some(data.into()));
    let shell = Shell::new().map_err(error)?;
    let driver = Driver {
        mailbox: Arc::clone(&startup.mailbox),
        counters: shell.counters(),
        engine: startup.engine.clone(),
        folder: folder.into(),
        empty: empty.into(),
        data: data.into(),
    };
    trace::set_on(true);
    thread::spawn(end_when_it_hangs);
    let name = name.to_string_lossy().into_owned();
    let report = PathBuf::from(report);
    let thread = thread::spawn(move || {
        let result = match &*name {
            "ahead" => driver.drive_ahead(),
            _ => driver.drive(&name),
        };
        let result = result.and_then(|(text, json)| {
            say(&text)?;
            fs::write(&report, json).map_err(|error| error.to_string())
        });
        step("quit");
        driver.command("app.quit");
        let is_done = result.is_ok();
        // The main thread waits for the result, and may never come to it.
        thread::spawn(move || {
            thread::sleep(CLOSE);
            let stage = crate::shutdown::reached();
            eprintln!("fastmedia: the window of the {name} pass does not close, it is at: {stage}");
            std::process::exit(i32::from(!is_done));
        });
        result
    });
    shell.run(Options::default(), startup).map_err(error)?;
    thread.join().map_err(|_| "the bench has crashed")?
}

struct Driver {
    mailbox: Arc<Mailbox>,
    counters: Counters,
    engine: Engine,
    folder: PathBuf,
    empty: PathBuf,
    data: PathBuf,
}

/// What it took to open the folder.
struct Opened {
    plates: f64,
    first: f64,
    /// All cells have a picture, however small.
    something: f64,
    complete: f64,
    cells: usize,
    pictures: usize,
    frames: usize,
    passes: u64,
    wakes: u64,
    /// Files of the store that were opened, with their bytes.
    store: (usize, u64),
    /// Media files that were opened, with the bytes that were read.
    files: (usize, u64),
    /// Of the decode threads, waits for the disk included.
    work: f64,
    /// Copies to the GPU in each frame that had some.
    copies: Times,
    /// The frame that took longest.
    slowest: Option<Seen>,
}

impl Driver {
    fn command(&self, command: &str) {
        let event = PlatformEvent::Menu(command.into());
        self.mailbox.send(Message::Platform(event));
    }

    fn open(&self, folder: &Path) {
        self.command(&format!("places.open {}", folder.display()));
    }

    /// Waits until no frame has come for a while.
    fn settle(&self) -> Result<(), String> {
        let start = Instant::now();
        loop {
            let last = seen().last().map(|seen| seen.at);
            if last.is_some_and(|last| last.elapsed() > QUIET) {
                return Ok(());
            }
            if start.elapsed() > PATIENCE {
                return Err("the window does not come to rest".into());
            }
            thread::sleep(LOOK_AGAIN * 20);
        }
    }

    fn open_and_wait(&self) -> Result<Opened, String> {
        let old = seen().iter().rev().find_map(|seen| seen.set);
        SEEN.lock().unwrap_or_else(PoisonError::into_inner).clear();
        trace::take();
        let (passes, wakes) = (self.counters.passes(), self.counters.turns());
        let start = Instant::now();
        self.open(&self.folder);
        let is_new = |seen: &Seen| seen.set.is_some() && seen.set != old;
        let last = loop {
            let done = seen().into_iter().find(|s| is_new(s) && s.is_complete());
            if let Some(done) = done {
                break done;
            }
            if start.elapsed() > PATIENCE {
                return Err(format!("not all thumbnails came: {:?}", seen().last()));
            }
            thread::sleep(LOOK_AGAIN);
        };
        let (passes, wakes) = (
            self.counters.passes() - passes,
            self.counters.turns() - wakes,
        );
        let events = trace::take();
        let seen = seen();
        let after = |which: &dyn Fn(&Seen) -> bool| {
            let first = seen.iter().find(|seen| is_new(seen) && which(seen));
            first.map_or(f64::NAN, |seen| millis(seen.at - start))
        };
        let of = |stage: Stage| events.iter().filter(move |event| event.stage == stage);
        let bytes = |stage: Stage| of(stage).map(|event| event.bytes).sum();
        let on_threads = events.iter().filter(|event| event.stage != Stage::Copy);
        let copies = of(Stage::Copy).map(|event| millis(event.took));
        Ok(Opened {
            plates: after(&|seen| seen.cells > 0),
            first: after(&|seen| seen.pictures > 0),
            something: after(&|seen| seen.cells > 0 && seen.pictures + seen.failed >= seen.cells),
            complete: millis(last.at - start),
            cells: last.cells,
            pictures: last.pictures,
            frames: seen.iter().filter(|seen| seen.at <= last.at).count(),
            passes,
            wakes,
            store: (of(Stage::StoreOpen).count(), bytes(Stage::StoreBytes)),
            files: (of(Stage::Open).count(), bytes(Stage::Read)),
            work: on_threads.map(|event| millis(event.own)).sum(),
            copies: Times::new(copies.collect()),
            slowest: slowest(seen.iter().filter(|seen| seen.at <= last.at)),
        })
    }

    fn drive(&self, name: &str) -> Result<(String, String), String> {
        self.settle()?;
        step("open");
        let first = self.open_and_wait()?;
        self.settle()?;
        step("leave");
        self.open(&self.empty);
        self.settle()?;
        step("open again");
        let again = self.open_and_wait()?;
        self.settle()?;
        step("scroll");
        let scroll = self.scroll();
        let mut text = String::new();
        let _ = writeln!(text, "\n{name}");
        first.write(&mut text, "open");
        again.write(&mut text, "again");
        scroll.write(&mut text);
        let json = format!(
            "{{\"pass\": {}, \"open\": {}, \"again\": {}, \"scroll\": {}}}",
            quoted(name),
            first.json(),
            again.json(),
            scroll.json(),
        );
        Ok((text, json))
    }

    /// The first visit to a folder whose thumbnails were made while the one above was open.
    fn drive_ahead(&self) -> Result<(String, String), String> {
        self.settle()?;
        step("open the folder above");
        let above = self.folder.parent().ok_or("the folder has none above it")?;
        trace::take();
        let rounds = self.engine.index_status().rounds;
        let start = Instant::now();
        self.open(above);
        step("make thumbnails ahead");
        let status = loop {
            let status = self.engine.index_status();
            if status.rounds > rounds && status.running == 0 {
                break status;
            }
            if start.elapsed() > AHEAD {
                return Err(format!("the work ahead does not end: {status:?}"));
            }
            thread::sleep(LOOK_AGAIN * 20);
        };
        let events = trace::take();
        let of = |stage: Stage| events.iter().filter(move |event| event.stage == stage);
        let spans = of(Stage::Thumb).map(|event| (event.start, event.start + event.took));
        let busy = covered(spans.collect());
        let on_threads = events.iter().filter(|event| event.stage != Stage::Copy);
        let work: f64 = on_threads.map(|event| millis(event.own)).sum();
        let read: u64 = of(Stage::Read).map(|event| event.bytes).sum();
        let store = size_of(&self.data).map_err(|error| error.to_string())?;
        self.settle()?;
        step("open");
        let opened = self.open_and_wait()?;
        let mut text = String::new();
        let _ = writeln!(
            text,
            "\nahead\nindex  {} thumbnails in {:.1} s of work, threads {work:.0} ms, {:.1} MB read, {:.1} MB in the store",
            status.made,
            busy.as_secs_f64(),
            read as f64 / 1e6,
            store as f64 / 1e6,
        );
        opened.write(&mut text, "open");
        let json = format!(
            "{{\"pass\": \"ahead\", \"index\": {{\"made\": {}, \"busy_ms\": {:.0}, \"thread_ms\": {work:.0}, \
             \"media_bytes\": {read}, \"store_bytes\": {store}}}, \"open\": {}}}",
            status.made,
            millis(busy),
            opened.json(),
        );
        Ok((text, json))
    }

    /// Down by one row for each refresh, and up again.
    fn scroll(&self) -> Scroll {
        SEEN.lock().unwrap_or_else(PoisonError::into_inner).clear();
        for command in ["browse.move down", "browse.move up"] {
            for _ in 0..ROWS {
                self.command(command);
                thread::sleep(Duration::from_micros(16_667));
            }
        }
        Scroll::new(&seen())
    }
}

impl Opened {
    fn write(&self, out: &mut String, name: &str) {
        let _ = writeln!(
            out,
            "{name:<6} {} cells: plates after {:.0} ms, first picture {:.0} ms, all something {:.0} ms, all sharp {:.0} ms; \
             {} frames, {} egui passes, {} wakes\n       \
             store: {} files, {:.1} MB; media: {} files, {:.1} MB; decode threads {:.0} ms\n       \
             copies in {} frames, ms p50 {:.2}, p95 {:.2}, max {:.2}",
            self.cells,
            self.plates,
            self.first,
            self.something,
            self.complete,
            self.frames,
            self.passes,
            self.wakes,
            self.store.0,
            self.store.1 as f64 / 1e6,
            self.files.0,
            self.files.1 as f64 / 1e6,
            self.work,
            self.copies.sorted.len(),
            self.copies.at(50),
            self.copies.at(95),
            self.copies.at(100),
        );
    }

    fn json(&self) -> String {
        // A folder in which nothing has a thumbnail.
        let or_null = |time: f64| match time.is_nan() {
            true => "null".into(),
            false => format!("{time:.1}"),
        };
        let (first, something) = (or_null(self.first), or_null(self.something));
        format!(
            "{{\"cells\": {}, \"pictures\": {}, \"plates_ms\": {:.1}, \"first_picture_ms\": {first}, \
             \"all_something_ms\": {something}, \"all_sharp_ms\": {:.1}, \"frames\": {}, \"egui_passes\": {}, \"wakes\": {}, \
             \"store_files\": {}, \"store_bytes\": {}, \"media_files\": {}, \"media_bytes\": {}, \
             \"thread_ms\": {:.1}, \"copy_ms\": {}, \"slowest_frame_ms\": {}}}",
            self.cells,
            self.pictures,
            self.plates,
            self.complete,
            self.frames,
            self.passes,
            self.wakes,
            self.store.0,
            self.store.1,
            self.files.0,
            self.files.1,
            self.work,
            self.copies.json(),
            frame_json(self.slowest),
        )
    }
}

/// Bytes of the thumbnails in a data folder.
fn size_of(data: &Path) -> std::io::Result<u64> {
    let mut folders = vec![data.join("cache").join("thumbs")];
    let mut size = 0;
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            // Asked by path, since a listing can have an old size on Windows.
            let about = fs::metadata(entry.path())?;
            match about.is_dir() {
                true => folders.push(entry.path()),
                false => size += about.len(),
            }
        }
    }
    Ok(size)
}

fn slowest<'a>(seen: impl Iterator<Item = &'a Seen>) -> Option<Seen> {
    seen.max_by_key(|seen| seen.work()).copied()
}

fn frame_json(frame: Option<Seen>) -> String {
    frame.map_or("null".into(), |frame| frame.steps_json())
}

struct Scroll {
    slowest: Option<Seen>,
    frames: usize,
    /// More than half a refresh.
    late: usize,
    refresh: f64,
    intervals: Times,
    work: Times,
    /// Frames in which a cell had no picture.
    with_plates: usize,
}

impl Scroll {
    fn new(seen: &[Seen]) -> Self {
        let refresh = seen.last().map_or(Duration::ZERO, |seen| seen.refresh);
        let gaps = seen.windows(2).map(|pair| pair[1].at - pair[0].at);
        let gaps: Vec<_> = gaps.collect();
        // The commands come 60 times a second at most.
        let due = refresh.max(Duration::from_micros(16_667));
        Self {
            slowest: slowest(seen.iter()),
            frames: seen.len(),
            late: gaps.iter().filter(|gap| **gap > due.mul_f32(1.5)).count(),
            refresh: millis(refresh),
            intervals: Times::new(gaps.into_iter().map(millis).collect()),
            work: Times::new(seen.iter().map(|seen| millis(seen.work())).collect()),
            with_plates: seen
                .iter()
                .filter(|seen| seen.pictures + seen.failed < seen.cells)
                .count(),
        }
    }

    fn write(&self, out: &mut String) {
        let _ = writeln!(
            out,
            "scroll {} frames, {} late, {} with plates; ms between p50 {:.1}, p95 {:.1}, max {:.1}; \
             work p50 {:.2}, p95 {:.2}, max {:.2}",
            self.frames,
            self.late,
            self.with_plates,
            self.intervals.at(50),
            self.intervals.at(95),
            self.intervals.at(100),
            self.work.at(50),
            self.work.at(95),
            self.work.at(100),
        );
    }

    fn json(&self) -> String {
        format!(
            "{{\"frames\": {}, \"late\": {}, \"with_plates\": {}, \"refresh_ms\": {:.2}, \
             \"interval_ms\": {}, \"work_ms\": {}, \"slowest_frame_ms\": {}}}",
            self.frames,
            self.late,
            self.with_plates,
            self.refresh,
            self.intervals.json(),
            self.work.json(),
            frame_json(self.slowest),
        )
    }
}
