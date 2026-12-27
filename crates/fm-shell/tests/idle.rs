//! Real windows: they rest, play, lose their device, and come and go.
//!
//! The event loop must run on the main thread, which the test harness does not give, so this file
//! has its own `main` that speaks the part of the harness protocol nextest needs. nextest starts
//! one process for each test.

use std::fs::File;
use std::path::Path;
use std::process::{Command, ExitCode, exit};
use std::time::{Duration, Instant};
use std::{env, thread};

use fm_shell::{Counters, Options, Shell, Startup, Waker};

/// Longer than the window waits for a picture before it appears without one.
const PICTURE_AFTER: Duration = Duration::from_millis(400);
/// Pipelines are built, layers freed and staging buffers dropped in this time.
const SETTLE: Duration = Duration::from_secs(7);
const REST: Duration = Duration::from_secs(5);
const TIMEOUT: Duration = Duration::from_secs(60);
const STEP: Duration = Duration::from_millis(20);
/// Turns of the loop while it rests. The system sends a window a few messages of its own.
const TURNS_AT_REST: u64 = 25;
/// After every launch AppKit checks whether the main thread responds: once per refresh, until ten
/// checks in a row were on time, or 500 times. Each check turns the loop, whatever the program does.
/// A slow machine needs all 500, which is about nine seconds. The check does not come back later.
const LAUNCH_CHECK: Duration = Duration::from_secs(if cfg!(target_os = "macos") { 30 } else { 0 });

type Check = fn(&Waker, &Counters) -> Result<(), String>;

const TESTS: [(&str, Check); 4] = [
    ("no_frames_at_rest", rest),
    ("a_film_redraws_without_a_pass_of_egui", film),
    ("the_picture_comes_back_after_a_lost_device", lost),
    ("a_second_window_opens_and_closes", second),
];

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let has = |flag: &str| args.iter().any(|arg| arg == flag);
    if has("--list") {
        if !has("--ignored") {
            for (name, _) in TESTS {
                #[expect(clippy::print_stdout)]
                {
                    println!("{name}: test");
                }
            }
        }
        return ExitCode::SUCCESS;
    }
    let no_display = ["DISPLAY", "WAYLAND_DISPLAY"]
        .iter()
        .all(|v| env::var_os(v).is_none());
    let program = env::current_exe().expect("path of the test");
    let passed = |mut command: Command| command.status().expect("start of the test").success();
    let code = |passed| {
        if passed {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        }
    };
    if cfg!(target_os = "linux") && no_display {
        let mut command = Command::new("xvfb-run");
        command.arg("-a").arg(program).args(&args);
        return code(passed(command));
    }
    let Some((_, check)) = TESTS.into_iter().find(|(name, _)| has(name)) else {
        // `cargo test` names no test. A process can have one event loop only.
        return code(TESTS.iter().all(|(name, _)| {
            let mut command = Command::new(&program);
            command.args(["--exact", name]);
            passed(command)
        }));
    };
    run(check);
    ExitCode::FAILURE
}

fn run(check: Check) {
    // Windows of the other tests would take the focus and cover this one. The end of the process
    // unlocks the file.
    let lock = Path::new(env!("CARGO_TARGET_TMPDIR")).join("windows.lock");
    let lock = File::create(lock).expect("lock file");
    lock.lock().expect("lock");
    let picture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus/a.jpg");
    let startup = Startup::delayed(vec![picture], true, PICTURE_AFTER).expect("threads");
    let shell = Shell::new().expect("event loop");
    let (waker, counters) = (shell.waker(), shell.counters());
    thread::spawn(move || {
        let result = until("the first pass", || counters.passes() > 0)
            .and_then(|()| check(&waker, &counters));
        if let Err(error) = &result {
            eprintln!("{error}");
        }
        exit(i32::from(result.is_err()));
    });
    let result = shell.run(Options::default(), startup);
    eprintln!("the loop ended early: {result:?}");
}

fn until(what: &str, done: impl Fn() -> bool) -> Result<(), String> {
    let start = Instant::now();
    while !done() {
        if start.elapsed() > TIMEOUT {
            return Err(format!("waited too long for {what}"));
        }
        thread::sleep(STEP);
    }
    Ok(())
}

fn rest(_: &Waker, counters: &Counters) -> Result<(), String> {
    thread::sleep(SETTLE);
    let start = Instant::now();
    while start.elapsed() < LAUNCH_CHECK {
        let turns = counters.turns();
        thread::sleep(Duration::from_secs(1));
        // The rate that is allowed below, so a loop that never sleeps fails there.
        if counters.turns() - turns <= TURNS_AT_REST / REST.as_secs() {
            break;
        }
    }
    let now = || (counters.frames(), counters.passes(), counters.turns());
    let mut before = now();
    thread::sleep(REST);
    let mut after = now();
    for _ in 0..3 {
        // Windows of other programs come and go too, and the loop has to answer them.
        if before.1 == after.1 && before.0 == after.0 {
            break;
        }
        before = after;
        thread::sleep(REST);
        after = now();
    }
    eprintln!("frames, passes and turns: {before:?} before the rest, {after:?} after it");
    if (before.0, before.1) != (after.0, after.1) {
        return Err("a window at rest was drawn".into());
    }
    if after.2 - before.2 > TURNS_AT_REST {
        return Err("the loop does not sleep".into());
    }
    Ok(())
}

fn film(waker: &Waker, counters: &Counters) -> Result<(), String> {
    thread::sleep(SETTLE);
    let passes = counters.passes();
    for _ in 0..30 {
        let frames = counters.frames();
        waker.media();
        until("the next frame of the film", || counters.frames() > frames)?;
    }
    match counters.passes() - passes {
        0 => Ok(()),
        more => Err(format!("{more} passes of egui during the film")),
    }
}

fn lost(waker: &Waker, counters: &Counters) -> Result<(), String> {
    for devices in 2..4 {
        let passes = counters.passes();
        waker.lose_device();
        until("another device", || counters.devices() == devices)?;
        // The layers come only after the picture, so a pass proves that both are back.
        until("the interface", || counters.passes() > passes)?;
    }
    rest(waker, counters)
}

fn second(waker: &Waker, counters: &Counters) -> Result<(), String> {
    let passes = counters.passes();
    waker.open_window();
    until("the second window", || counters.windows() == 2)?;
    until("its interface", || counters.passes() > passes)?;
    waker.close_window();
    until("the end of the second window", || counters.windows() == 1)?;
    let frames = counters.frames();
    waker.media();
    until("a frame of the first window", || counters.frames() > frames)
}
