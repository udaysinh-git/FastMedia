//! A window whose picture arrives late, from another thread, and then rests.
//!
//! The event loop must run on the main thread, which the test harness does not give, so this file
//! has its own `main` that speaks the part of the harness protocol nextest needs.

use std::path::Path;
use std::process::{Command, ExitCode, exit};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use std::{env, thread};

use fm_shell::{Dirty, Frame, Options, PresentError, Presented, Presenter, Shell, Startup};
use winit::window::Window;

const NAME: &str = "no_frames_at_rest";
const PICTURE_AFTER: Duration = Duration::from_millis(400);
const SETTLE: Duration = Duration::from_secs(2);
const REST: Duration = Duration::from_secs(5);
const TIMEOUT: Duration = Duration::from_secs(60);

struct Late {
    inner: Startup,
    window: Option<Arc<Window>>,
    ready: Arc<AtomicBool>,
}

impl Presenter for Late {
    fn attach(&mut self, window: Arc<Window>) -> Result<(), PresentError> {
        assert_ne!(
            window.is_visible(),
            Some(true),
            "the window must start hidden"
        );
        self.window = Some(window.clone());
        self.inner.attach(window)
    }

    fn poll(&mut self) -> Result<Dirty, PresentError> {
        if self.ready.load(Ordering::Acquire) {
            self.inner.poll()
        } else {
            Ok(Dirty::empty())
        }
    }

    fn present(&mut self, frame: &Frame) -> Result<Presented, PresentError> {
        if !self.ready.load(Ordering::Acquire) {
            return Ok(Presented::NotReady);
        }
        // X11 reports visibility only after the server has answered.
        if cfg!(any(windows, target_os = "macos")) {
            let visible = self.window.as_ref().and_then(|window| window.is_visible());
            assert_eq!(
                visible,
                Some(true),
                "the window must not wait for the picture"
            );
        }
        self.inner.present(frame)
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let has = |flag: &str| args.iter().any(|arg| arg == flag);
    if has("--list") {
        if !has("--ignored") {
            #[expect(clippy::print_stdout)]
            {
                println!("{NAME}: test");
            }
        }
        return ExitCode::SUCCESS;
    }
    let no_display = ["DISPLAY", "WAYLAND_DISPLAY"]
        .iter()
        .all(|v| env::var_os(v).is_none());
    if cfg!(target_os = "linux") && no_display {
        let program = env::current_exe().expect("path of the test");
        let status = Command::new("xvfb-run")
            .arg("-a")
            .arg(program)
            .args(&args)
            .status();
        let passed = status.expect("xvfb-run").success();
        return if passed {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }
    run();
    ExitCode::FAILURE
}

fn run() {
    let picture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus/a.jpg");
    let mut startup = Startup::new(Some(picture), true).expect("decoder");
    let shell = Shell::new().expect("event loop");
    startup.open_gpu(&shell).expect("GPU thread");
    let ready = Arc::new(AtomicBool::new(false));
    let presenter = Late {
        inner: startup,
        window: None,
        ready: ready.clone(),
    };
    let (waker, frames) = (shell.waker(), shell.frames());
    thread::spawn(move || {
        thread::sleep(PICTURE_AFTER);
        ready.store(true, Ordering::Release);
        waker.wake();
        let start = Instant::now();
        while frames.get() == 0 {
            if start.elapsed() > TIMEOUT {
                eprintln!("the wake led to no frame");
                exit(1);
            }
            thread::sleep(Duration::from_millis(20));
        }
        thread::sleep(SETTLE);
        let before = frames.get();
        thread::sleep(REST);
        let after = frames.get();
        eprintln!("{before} frames before the rest, {after} after it");
        exit(i32::from(before != after));
    });
    let result = shell.run(Options::default(), presenter);
    eprintln!("the loop ended early: {result:?}");
}
