//! The end of the program: which stage it is at, and a watchdog that ends the process when a stage
//! hangs. Without it a process without a window would keep files and the instance channel.

use std::io::Write as _;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, UNIX_EPOCH};
use std::{env, fs, io, thread};

use fm_config::Paths;

use crate::startup::spawn;
use crate::viewer::tools::save;
use crate::{keep, system};

/// From the last window to the end of the process. The waits for single threads are shorter.
const GRACE: Duration = Duration::from_secs(5);
/// For the last work of the watchdog itself, which may hang as well.
const LAST: Duration = Duration::from_secs(2);
/// For changes of the state that are still being written.
const SAVE: Duration = Duration::from_secs(1);
/// Exit code of a process that the watchdog has ended, unless there was an error before.
const STUCK: i32 = 70;
/// Prints each stage with its time.
const LOG: &str = "FASTMEDIA_QUIT_LOG";
/// For tests: the stage with this name never ends.
#[cfg(feature = "automation")]
const HANG: &str = "FASTMEDIA_HANG_AT";

pub const LOG_FILE: &str = "shutdown.log";

type Rescue = Box<dyn FnOnce() + Send>;

struct Progress {
    begun: Option<Instant>,
    stage: &'static str,
    /// Why the program ends, if that is an error.
    problem: Option<String>,
    rescue: Option<Rescue>,
    gpu_is_left: bool,
    is_over: bool,
}

static PROGRESS: Mutex<Progress> = Mutex::new(Progress {
    begun: None,
    stage: "not begun",
    problem: None,
    rescue: None,
    gpu_is_left: false,
    is_over: false,
});

fn progress() -> MutexGuard<'static, Progress> {
    PROGRESS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The program is about to leave the event loop. With `watched` the process ends after [`GRACE`],
/// whatever still runs then. `problem` is the error that the process would have ended with.
pub(crate) fn begin(watched: bool, problem: Option<String>) {
    if problem.is_some() {
        progress().problem = problem;
    }
    if progress().begun.replace(Instant::now()).is_some() {
        return;
    }
    if watched && let Err(error) = spawn("watchdog", watch) {
        tracing::warn!(%error, "nothing watches the end of the program");
    }
    stage("event loop");
}

/// Names what the program does next on its way out.
pub fn stage(name: &'static str) {
    let mut now = progress();
    now.stage = name;
    let begun = now.begun;
    drop(now);
    if let Some(begun) = begun
        && env::var_os(LOG).is_some()
    {
        print(&format!(
            "quit: {name} at {} ms",
            begun.elapsed().as_millis()
        ));
    }
    #[cfg(feature = "automation")]
    if env::var(HANG).is_ok_and(|hangs| hangs == name) {
        loop {
            thread::park();
        }
    }
}

/// The stage that was reached last.
pub(crate) fn reached() -> &'static str {
    progress().stage
}

/// `work` runs before the watchdog ends the process, and only then.
pub(crate) fn before_the_watchdog(work: impl FnOnce() + Send + 'static) {
    progress().rescue = Some(Box::new(work));
}

/// The GPU still has work, and nothing may wait for it any more.
pub(crate) fn leave_gpu() {
    progress().gpu_is_left = true;
}

/// Nothing is left that could hang. Only the user may still read why the program ends.
pub fn over() {
    progress().is_over = true;
}

/// The last call of the program. Ends the process here if the GPU was left with work, since the usual
/// way out runs parts of the driver. After an error a thread can still be in the driver as well.
pub fn finish(code: u8) {
    if progress().gpu_is_left || code != 0 {
        fm_platform::end_process(code.into());
    }
}

/// Unlike `eprintln`, it does not panic when nobody reads.
fn print(text: &str) {
    let _ = writeln!(io::stderr(), "fastmedia: {text}");
}

fn watch() {
    thread::sleep(GRACE);
    if save::is_writing() {
        // Slow and no hang. The stages after it get their time again.
        save::finish(system::SAVES);
        thread::sleep(GRACE);
    }
    if progress().is_over {
        return;
    }
    let (stage, rescue, problem) = {
        let mut now = progress();
        (now.stage, now.rescue.take(), now.problem.take())
    };
    // The error comes first, a hang must not hide it.
    let code = problem.as_ref().map_or(STUCK, |_| 1);
    if let Some(problem) = problem {
        print(&problem);
    }
    let text = format!(
        "the watchdog has ended the process {}, because the shutdown hung for {} s at: {stage}",
        std::process::id(),
        GRACE.as_secs(),
    );
    tracing::error!("{text}");
    print(&text);
    let last = spawn("last", move || {
        if let Some(paths) = keep::paths()
            && let Err(error) = write_log(&paths, &text)
        {
            print(&format!("cannot write {LOG_FILE}: {error}"));
        }
        keep::finish(SAVE);
        if let Some(rescue) = rescue {
            rescue();
        }
    });
    let until = Instant::now() + LAST;
    while last.as_ref().is_ok_and(|last| !last.is_finished()) && Instant::now() < until {
        thread::sleep(Duration::from_millis(5));
    }
    fm_platform::end_process(code);
}

/// Hangs should be rare, so the file only grows by a line for each.
fn write_log(paths: &Paths, text: &str) -> io::Result<()> {
    fs::create_dir_all(&paths.logs)?;
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(paths.logs.join(LOG_FILE))?;
    let now = UNIX_EPOCH.elapsed().map_or(0, |now| now.as_secs());
    let [year, month, day, hour, minute, second] =
        fm_platform::local_time(now as i64).unwrap_or_default();
    writeln!(
        file,
        "{year}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02} {text}"
    )
}
