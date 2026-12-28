//! `fastmedia --bench-start [file or folder]`: starts the program some times and tells when each
//! step of the start was done, in milliseconds after the system has made the process.
//!
//! Each start is a process of its own with [`MEASURE`], which goes the way of every other start up
//! to the first frame with the interface, or to the thumbnails of the folder. Without a path that
//! is the folder in which the program begins.

use std::collections::HashSet;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use std::{env, fs, thread};

use fm_core::{Demand, Mark, Timeline};
use fm_engine::{Engine, ThumbState};
use fm_gpu::{GpuContext, wgpu};
use fm_platform::PlatformEvent;

use super::{millis, say};
use crate::args::remote_url;
use crate::event_loop::ShellError;
use crate::screen::ScreenOut;
use crate::startup::{Message, Startup, spawn};

pub const FLAG: &str = "--bench-start";
/// One start, with the file for its marks. A plain option of [`Args`](crate::Args).
pub const MEASURE: &str = "--measure-start";
const USAGE: &str =
    "usage: fastmedia --bench-start [file or folder] [--runs N] [--data-dir <folder>]";
const RUNS: usize = 5;
/// For the thumbnails of a folder that has none yet.
const PATIENCE: Duration = Duration::from_secs(30);
/// For the end of the program after that.
const CLOSE: Duration = Duration::from_secs(10);
const LOOK_AGAIN: Duration = Duration::from_millis(5);

pub(crate) fn is_on() -> bool {
    Timeline::global().is_measured()
}

/// Call it at once in a process that is measured. The libraries that are loaded from now on go
/// into the report.
pub fn listen() {
    let marks = Timeline::global();
    marks.measure();
    let before = fm_platform::loaded_libraries();
    marks.note(Duration::ZERO, || {
        format!("loaded before main: {}", before.join(" "))
    });
    fm_platform::watch_libraries(|name| {
        Timeline::global().note(Duration::ZERO, || format!("load {name}"));
    });
}

/// Work of the interface thread that lasts longer goes into the report of a measured start.
const SLOW: Duration = Duration::from_millis(15);

/// Notes how long a step of the interface thread takes, when it is slow.
pub(crate) struct Step(Option<(&'static str, Instant)>);

pub(crate) fn step(name: &'static str) -> Step {
    Step(is_on().then(|| (name, Instant::now())))
}

impl Drop for Step {
    fn drop(&mut self) {
        let Some((name, begun)) = self.0 else { return };
        let took = begun.elapsed();
        if took >= SLOW {
            Timeline::global().note(took, || format!("{name} {:.0}", millis(took)));
        }
    }
}

/// After the present of each frame that shows the browser, while a start is measured.
pub(crate) fn presented(engine: &Engine, demand: Option<&Demand>, out: &ScreenOut) {
    let cells = &out.regions.cells;
    let Some((first, _)) = cells.first() else {
        return;
    };
    let marks = Timeline::global();
    marks.mark(Mark::GridPresent);
    let range = demand.and_then(|demand| demand.visible.first());
    let Some(range) = range.filter(|range| range.set == first.set) else {
        return;
    };
    let drawn: HashSet<_> = out.thumbs.iter().map(|(key, _)| *key).collect();
    let is_there = cells
        .iter()
        .all(|(item, _)| match engine.thumb(*item, range.bucket) {
            ThumbState::Ready(key) => drawn.contains(&key),
            ThumbState::Pending => false,
            ThumbState::Failed => true,
        });
    if is_there {
        marks.mark(Mark::ThumbsPresent);
    }
}

/// After each frame: waits on a thread of its own until the GPU has drawn the first picture and the
/// thumbnails.
pub(crate) fn follow_gpu(gpu: &GpuContext) {
    static ASKED: [AtomicBool; 2] = [const { AtomicBool::new(false) }; 2];
    let marks = Timeline::global();
    let pairs = [
        (Mark::FirstPresent, Mark::FirstDrawn),
        (Mark::ThumbsPresent, Mark::ThumbsDrawn),
    ];
    for ((present, drawn), asked) in pairs.into_iter().zip(&ASKED) {
        if marks.get(present).is_none() || asked.swap(true, Ordering::Relaxed) {
            continue;
        }
        gpu.queue.on_submitted_work_done(move || marks.mark(drawn));
        let device = gpu.device.clone();
        let asked = spawn("measure GPU", move || {
            let begun = Instant::now();
            // A blocking wait would hold up the next frame.
            while marks.get(drawn).is_none() && begun.elapsed() < PATIENCE {
                if device.poll(wgpu::PollType::Poll).is_err() {
                    return;
                }
                thread::sleep(Duration::from_millis(1));
            }
        });
        if let Err(error) = asked {
            tracing::warn!(%error, "the work of the GPU is not measured");
        }
    }
}

/// Ends the program once the start is complete, and writes its marks into `file`.
pub fn watch(startup: &Startup, file: PathBuf) -> Result<(), ShellError> {
    let mailbox = Arc::clone(&startup.mailbox);
    let path = startup.files.first().cloned();
    spawn("measure", move || {
        let is_folder = path.is_none_or(|path| remote_url(&path).is_none() && path.is_dir());
        let wanted: &[Mark] = if is_folder {
            &[Mark::ThumbsDrawn]
        } else {
            &[Mark::SharpPresent, Mark::InterfacePresent, Mark::FirstDrawn]
        };
        let marks = Timeline::global();
        let begun = Instant::now();
        let is_done = || wanted.iter().all(|mark| marks.get(*mark).is_some());
        while !is_done() && begun.elapsed() < PATIENCE {
            thread::sleep(LOOK_AGAIN);
        }
        if let Err(error) = fs::write(&file, marks.to_json()) {
            eprintln!("fastmedia: {}: {error}", file.display());
        }
        let _ = fs::write(file.with_extension("slow"), marks.notes());
        mailbox.send(Message::Platform(PlatformEvent::Menu("app.quit".into())));
        thread::sleep(CLOSE);
        std::process::exit(1);
    })?;
    Ok(())
}

#[derive(Debug, PartialEq)]
struct Asked {
    path: Option<PathBuf>,
    runs: usize,
    data_dir: Option<PathBuf>,
}

fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Asked, String> {
    let mut asked = Asked {
        path: None,
        runs: RUNS,
        data_dir: None,
    };
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg == "--runs" {
            let number = args.next().and_then(|text| text.to_str()?.parse().ok());
            asked.runs = number.filter(|runs| *runs > 0).ok_or(USAGE)?;
        } else if arg == "--data-dir" {
            asked.data_dir = Some(args.next().ok_or(USAGE)?.into());
        } else if asked.path.is_none() && !arg.as_encoded_bytes().starts_with(b"-") {
            asked.path = Some(arg.into());
        } else {
            return Err(USAGE.into());
        }
    }
    Ok(asked)
}

/// Runs the command. `args` follow [`FLAG`].
pub fn run(args: impl IntoIterator<Item = OsString>) -> Result<(), String> {
    let asked = parse(args)?;
    let file = env::temp_dir().join(format!("fastmedia-start-{}.json", std::process::id()));
    let notes = file.with_extension("slow");
    let mut starts = Vec::new();
    let mut steps = String::new();
    for run in 0..asked.runs {
        starts.push(start(&asked, &file)?);
        // The first start reads the most from the disk.
        if run == 0 {
            steps = fs::read_to_string(&notes).unwrap_or_default();
        }
    }
    let _ = fs::remove_file(&notes);
    let what = match &asked.path {
        Some(path) => path.display().to_string(),
        None => "the start folder".into(),
    };
    say(&format!(
        "Start with {what}, {} times, in ms since the process was made\n{}\n\
         Libraries and slow steps of the first run: when, what, how long\n{steps}",
        asked.runs,
        table(&starts)
    ))
}

/// Milliseconds for each of `Mark::ALL`.
type Marks = Vec<Option<f64>>;

fn start(asked: &Asked, file: &Path) -> Result<Marks, String> {
    let failed = |error: std::io::Error| error.to_string();
    let mut command = Command::new(env::current_exe().map_err(failed)?);
    command.arg(MEASURE).arg(file);
    if let Some(folder) = &asked.data_dir {
        command.arg("--data-dir").arg(folder);
    }
    let begun = Instant::now();
    let status = command.arg("--").args(&asked.path).status();
    let status = status.map_err(failed)?;
    let took = millis(begun.elapsed());
    let text = fs::read_to_string(file);
    let text = text.map_err(|error| format!("the start has failed ({status}): {error}"))?;
    fs::remove_file(file).map_err(failed)?;
    if !status.success() {
        eprintln!("fastmedia: the program did not end well after {took:.0} ms: {status}");
    }
    Ok(times(&text))
}

/// Reads what [`Timeline::to_json`] has written.
fn times(json: &str) -> Marks {
    let time = |mark: Mark| {
        let name = format!("\"{}\": ", mark.name());
        let (_, rest) = json.split_once(&name)?;
        rest.split([',', '}']).next()?.parse().ok()
    };
    Mark::ALL.into_iter().map(time).collect()
}

/// One line for each mark that a start has set, by the median.
fn table(starts: &[Marks]) -> String {
    let mut lines = Vec::new();
    for (index, mark) in Mark::ALL.into_iter().enumerate().skip(1) {
        let first = starts.first().and_then(|marks| marks[index]);
        let times = starts.iter().filter_map(|marks| marks[index]);
        let mut times: Vec<_> = times.collect();
        times.sort_by(f64::total_cmp);
        if let (Some(fastest), Some(slowest)) = (times.first(), times.last()) {
            let median = times[(times.len() - 1) / 2];
            lines.push((mark, first, median, *fastest, *slowest));
        }
    }
    lines.sort_by(|a, b| a.2.total_cmp(&b.2));
    let mut text = format!(
        "{:<18}{:>9}{:>9}{:>9}{:>9}\n",
        "", "first run", "median", "fastest", "slowest"
    );
    for (mark, first, median, fastest, slowest) in lines {
        let first = first.map_or_else(|| "none".into(), |first| format!("{first:.1}"));
        let _ = writeln!(
            text,
            "{:<18}{first:>9}{median:>9.1}{fastest:>9.1}{slowest:>9.1}",
            mark.name()
        );
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Vec<OsString> {
        text.split_whitespace().map(OsString::from).collect()
    }

    #[test]
    fn the_command_takes_a_path_and_a_count() {
        let asked = parse(words("a.jpg --runs 3 --data-dir data")).unwrap();
        assert_eq!(asked.path, Some("a.jpg".into()));
        assert_eq!(asked.runs, 3);
        assert_eq!(asked.data_dir, Some("data".into()));
        assert_eq!(parse(words("")).unwrap().runs, RUNS);
        for wrong in ["--runs", "--runs 0", "--what", "a.jpg b.jpg"] {
            assert!(parse(words(wrong)).is_err(), "{wrong}");
        }
    }

    #[test]
    fn the_table_has_the_marks_in_the_order_of_their_time() {
        let age = Duration::from_millis(20);
        let marks = Timeline::new(Instant::now() - age);
        marks.mark(Mark::LoopReady);
        let one = times(&marks.to_json());
        assert!(one[Mark::LoopReady as usize].is_some_and(|time| time >= 20.0));
        assert_eq!(one[Mark::Shown as usize], None);
        let mut two = one.clone();
        two[Mark::Main as usize] = Some(1.5);
        let text = table(&[one, two]);
        let names: Vec<_> = text.lines().skip(1).map(|line| &line[..9]).collect();
        assert_eq!(names, ["main     ", "loop_read"], "{text}");
        assert!(text.contains("none"), "{text}");
    }
}
