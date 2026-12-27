//! The title strip, the menu bar and opened files on macOS.
//!
//! AppKit needs the main thread, which the test harness does not give, so this file has its own
//! `main` that speaks the part of the harness protocol nextest needs. nextest starts one process
//! for each test.

#[cfg(target_os = "macos")]
fn main() -> std::process::ExitCode {
    macos::main()
}

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
mod macos {
    #![allow(unsafe_code)]

    use std::fs::{self, OpenOptions};
    use std::io::Write as _;
    use std::path::{Path, PathBuf};
    use std::process::{Command, ExitCode};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};
    use std::{env, thread};

    use fm_platform::{
        EventSink, MenuItem, PlatformEvent, StripLayout, StripRect, WindowFrame, attach_frame,
        install, set_menu, window_attributes,
    };
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{MainThreadMarker, msg_send};
    use objc2_app_kit::{
        NSApplication, NSEvent, NSEventModifierFlags, NSEventType, NSView, NSWindow,
        NSWindowButton, NSWindowStyleMask,
    };
    use objc2_foundation::{NSArray, NSPoint, NSRect, NSString, NSURL};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use winit::application::ApplicationHandler;
    use winit::dpi::LogicalSize;
    use winit::event::WindowEvent;
    use winit::event_loop::{ActiveEventLoop, EventLoop};
    use winit::platform::pump_events::EventLoopExtPumpEvents;
    use winit::window::{Fullscreen, Window, WindowId};

    const LONG: Duration = Duration::from_secs(30);
    const CHILD: &str = "--opened-as-bundle";

    const TESTS: [(&str, fn()); 5] = [
        ("opened_files_reach_the_program", opened),
        ("a_bundle_gets_files_from_open", bundle),
        ("the_traffic_lights_stay_in_the_middle_of_the_strip", lights),
        ("the_strip_takes_presses_and_leaves_buttons_alone", presses),
        ("the_menu_bar_runs_commands", menu),
    ];

    pub fn main() -> ExitCode {
        let args: Vec<String> = env::args().skip(1).collect();
        if args.first().is_some_and(|arg| arg == CHILD) {
            child(Path::new(&args[1]));
            return ExitCode::SUCCESS;
        }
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
        if let Some((_, test)) = TESTS.into_iter().find(|(name, _)| has(name)) {
            test();
            return ExitCode::SUCCESS;
        }
        // `cargo test` names no test. A process can have one event loop only.
        let program = env::current_exe().expect("path of the test");
        let passed = TESTS.iter().all(|(name, _)| {
            let status = Command::new(&program).args(["--exact", name]).status();
            status.expect("start of the test").success()
        });
        if passed {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        }
    }

    type Events = Arc<Mutex<Vec<PlatformEvent>>>;

    fn sink() -> (EventSink, Events) {
        let events = Events::default();
        let kept = events.clone();
        (
            Arc::new(move |event| kept.lock().expect("a panic").push(event)),
            events,
        )
    }

    struct App {
        window: Option<Window>,
        frame: Option<Box<dyn WindowFrame>>,
        sink: EventSink,
        /// Presses that reach the program.
        presses: u32,
    }

    impl ApplicationHandler for App {
        fn resumed(&mut self, event_loop: &ActiveEventLoop) {
            let attributes =
                Window::default_attributes().with_inner_size(LogicalSize::new(500, 400));
            let window = event_loop
                .create_window(window_attributes(attributes, None))
                .expect("a window");
            self.frame = Some(attach_frame(&window, &self.sink).expect("a frame"));
            self.window = Some(window);
        }

        fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
            if matches!(event, WindowEvent::MouseInput { .. }) {
                self.presses += 1;
            }
        }
    }

    /// The field order ends the frame before the window.
    struct Stage {
        app: App,
        event_loop: EventLoop<()>,
        events: Events,
    }

    impl Stage {
        fn new() -> Self {
            let event_loop = EventLoop::new().expect("an event loop");
            let (sink, events) = sink();
            install(&sink).expect("the hooks");
            let mut stage = Self {
                app: App {
                    window: None,
                    frame: None,
                    sink,
                    presses: 0,
                },
                event_loop,
                events,
            };
            stage.until("window", |stage| stage.app.window.is_some());
            stage
        }

        fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
            let begun = Instant::now();
            while !done(self) {
                assert!(begun.elapsed() < LONG, "no {what}: {:?}", self.events);
                let step = Some(Duration::from_millis(10));
                self.event_loop.pump_app_events(step, &mut self.app);
            }
        }

        fn window(&self) -> &Window {
            self.app.window.as_ref().expect("a window")
        }

        fn frame(&mut self) -> &mut dyn WindowFrame {
            self.app.frame.as_mut().expect("a frame").as_mut()
        }

        fn view(&self) -> Retained<NSView> {
            let handle = self.window().window_handle().expect("a handle");
            let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
                panic!("not an AppKit window");
            };
            // SAFETY: winit's view, which lives as long as the window.
            unsafe { Retained::retain(handle.ns_view.as_ptr().cast::<NSView>()) }.expect("a view")
        }

        fn ns_window(&self) -> Retained<NSWindow> {
            self.view().window().expect("a window")
        }

        /// Sets a strip with a button of the program from x = 200 to 260 points.
        fn set_strip(&mut self, height: f32) {
            let scale = self.window().scale_factor() as f32;
            self.frame().set_strip(&StripLayout {
                height: height * scale,
                buttons: Vec::new(),
                interactive: vec![StripRect {
                    x: 200.0 * scale,
                    y: 0.0,
                    width: 60.0 * scale,
                    height: height * scale,
                }],
            });
        }

        fn lights(&self) -> Vec<NSRect> {
            let window = self.ns_window();
            let kinds = [
                NSWindowButton::CloseButton,
                NSWindowButton::MiniaturizeButton,
                NSWindowButton::ZoomButton,
            ];
            let button = |kind| window.standardWindowButton(kind).expect("a button");
            let place = |button: Retained<objc2_app_kit::NSButton>| {
                button.convertRect_toView(button.bounds(), None)
            };
            kinds.into_iter().map(button).map(place).collect()
        }

        fn check_lights(&self, height: f64) {
            let top = self.ns_window().frame().size.height;
            let lights = self.lights();
            assert_eq!(lights[0].origin.x, 12.0, "{lights:?}");
            assert!(lights[0].origin.x < lights[1].origin.x, "{lights:?}");
            assert!(lights[1].origin.x < lights[2].origin.x, "{lights:?}");
            for light in &lights {
                let middle = top - light.origin.y - light.size.height / 2.0;
                assert!((middle - height / 2.0).abs() <= 1.0, "{height}: {lights:?}");
            }
        }

        fn press(&self, x: f64, from_top: f64, clicks: isize) {
            let window = self.ns_window();
            let at = NSPoint::new(x, window.frame().size.height - from_top);
            let app = NSApplication::sharedApplication(main_thread());
            for kind in [NSEventType::LeftMouseDown, NSEventType::LeftMouseUp] {
                let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
                    kind,
                    at,
                    NSEventModifierFlags::empty(),
                    0.0,
                    window.windowNumber(),
                    None,
                    0,
                    clicks,
                    1.0,
                );
                app.postEvent_atStart(&event.expect("an event"), false);
            }
        }
    }

    fn main_thread() -> MainThreadMarker {
        MainThreadMarker::new().expect("the main thread")
    }

    fn opened() {
        let stage = Stage::new();
        let app = NSApplication::sharedApplication(main_thread());
        let delegate = app.delegate().expect("a delegate");
        let delegate: &AnyObject = delegate.as_ref();
        let url = |text| NSURL::URLWithString(&NSString::from_str(text)).expect("a URL");
        let urls = [
            url("file:///tmp/Schl%C3%B6sser%20%23%201.jpg"),
            url("https://example.com/a.jpg"),
            url("file:///tmp/b.png"),
        ];
        let urls = NSArray::from_retained_slice(&urls);
        // SAFETY: the method that `install` has added, with its arguments.
        let () = unsafe { msg_send![delegate, application: &*app, openURLs: &*urls] };
        let files = vec!["/tmp/Schlösser # 1.jpg".into(), "/tmp/b.png".into()];
        let events = stage.events.lock().expect("a panic");
        assert_eq!(*events, [PlatformEvent::OpenFiles(files)]);
    }

    fn lights() {
        let mut stage = Stage::new();
        stage.check_lights(32.0);
        for height in [40.0, 64.0, 32.0] {
            stage.set_strip(height);
            stage.check_lights(f64::from(height));
        }
        let scale = stage.window().scale_factor() as f32;
        let [left, right] = stage.frame().insets();
        let end = stage.lights()[2];
        assert!(f64::from(left / scale) > end.origin.x + end.size.width);
        assert_eq!(right, 0.0);

        let width = stage.window().inner_size().width;
        let _ = stage
            .window()
            .request_inner_size(LogicalSize::new(640, 480));
        stage.until("new size", |stage| {
            stage.window().inner_size().width != width
        });
        stage.window().set_title("another name");
        stage.frame().set_dark(true);
        stage.frame().set_dark(false);
        let begun = Instant::now();
        stage.until("rest", |_| begun.elapsed() > Duration::from_millis(500));
        stage.check_lights(32.0);

        let is_full = |stage: &Stage| {
            let mask = stage.ns_window().styleMask();
            mask.contains(NSWindowStyleMask::FullScreen)
        };
        let full = Some(Fullscreen::Borderless(None));
        stage.window().set_fullscreen(full);
        stage.until("full screen", is_full);
        assert_eq!(stage.frame().insets(), [0.0; 2]);
        let begun = Instant::now();
        stage.until("rest", |_| begun.elapsed() > Duration::from_secs(2));
        stage.window().set_fullscreen(None);
        stage.until("window", |stage| !is_full(stage));
        let begun = Instant::now();
        stage.until("rest", |_| begun.elapsed() > Duration::from_secs(2));
        stage.check_lights(32.0);
    }

    fn presses() {
        let mut stage = Stage::new();
        stage.set_strip(32.0);
        let begun = Instant::now();
        stage.until("rest", |_| begun.elapsed() > Duration::from_millis(500));

        // The title bar of the system lies over our button, but lets the press through.
        stage.press(230.0, 16.0, 1);
        stage.until("press on a button", |stage| stage.app.presses == 2);
        stage.press(230.0, 200.0, 1);
        stage.until("press on the picture", |stage| stage.app.presses == 4);

        assert!(!stage.ns_window().isZoomed());
        stage.press(400.0, 16.0, 2);
        stage.until("larger window", |stage| stage.ns_window().isZoomed());
        // The release alone has no press before it.
        assert!(stage.app.presses <= 5);
    }

    fn menu() {
        let stage = Stage::new();
        let command = |command: &str, key: Option<&str>, checked| MenuItem::Command {
            command: command.into(),
            title: format!("Title of {command}"),
            key: key.map(Into::into),
            enabled: true,
            checked,
        };
        let items = |checked| {
            let program = MenuItem::Submenu {
                title: "Program".into(),
                items: vec![
                    command("system.about", None, false),
                    command("system.services", None, false),
                    MenuItem::Separator,
                    command("app.quit", Some("Ctrl+Q"), false),
                ],
            };
            let view = MenuItem::Submenu {
                title: "View".into(),
                items: vec![command("window.on_top", Some("F"), checked)],
            };
            [program, view]
        };
        set_menu(&items(true));
        let app = NSApplication::sharedApplication(main_thread());
        let bar = app.mainMenu().expect("a menu bar");
        let sub = |index| bar.itemAtIndex(index).and_then(|item| item.submenu());
        let (program, view) = (sub(0).expect("a menu"), sub(1).expect("a menu"));
        assert_eq!(program.numberOfItems(), 4);
        let quit = program.itemAtIndex(3).expect("an entry");
        assert_eq!(quit.keyEquivalent().to_string(), "q");
        let on_top = view.itemAtIndex(0).expect("an entry");
        assert_eq!(on_top.keyEquivalent().to_string(), "");
        assert_eq!(on_top.state(), 1);

        program.performActionForItemAtIndex(3);
        view.performActionForItemAtIndex(0);
        let told = ["app.quit", "window.on_top"].map(|name| PlatformEvent::Menu(name.into()));
        assert_eq!(*stage.events.lock().expect("a panic"), told);

        set_menu(&items(true));
        let same = app.mainMenu().expect("a menu bar");
        assert_eq!(Retained::as_ptr(&bar), Retained::as_ptr(&same));
        set_menu(&items(false));
        let other = app.mainMenu().expect("a menu bar");
        assert_ne!(Retained::as_ptr(&bar), Retained::as_ptr(&other));
    }

    /// Makes a bundle of this program and opens files with it, as Finder does.
    fn bundle() {
        let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join("opened");
        let _ = fs::remove_dir_all(&root);
        let bundle = root.join("Opened.app");
        let program = bundle.join("Contents/MacOS/opened");
        fs::create_dir_all(program.parent().expect("a folder")).expect("a folder");
        fs::copy(env::current_exe().expect("a path"), &program).expect("a copy");
        let list = include_str!("Opened.plist");
        fs::write(bundle.join("Contents/Info.plist"), list).expect("a file");
        run(Command::new("codesign")
            .args(["--force", "--sign", "-"])
            .arg(&bundle));

        let root = root.canonicalize().expect("a path");
        let files = ["a.jpg", "b c.png", "d.txt"].map(|name| root.join(name));
        for file in &files {
            fs::write(file, name(file)).expect("a file");
        }
        let log = root.join("log.txt");
        let open = |files: &[PathBuf]| {
            let mut command = Command::new("open");
            command.arg("-a").arg(&bundle).args(files);
            command.args(["--args", CHILD]).arg(&log);
            run(&mut command);
        };
        open(&files[..2]);
        let first = format!("{}\nresumed\n", lines(&files[..2]));
        wait(&log, &first);
        // The program runs already.
        open(&files[2..]);
        wait(&log, &format!("{first}{}\n", lines(&files[2..])));
    }

    fn run(command: &mut Command) {
        let status = command.status().expect("a program of macOS");
        assert!(status.success(), "{command:?}");
    }

    fn name(file: &Path) -> String {
        file.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into()
    }

    fn lines(files: &[PathBuf]) -> String {
        let files = files.iter().map(|file| file.display().to_string());
        format!("opened {}", files.collect::<Vec<_>>().join(", "))
    }

    /// `open` keeps the order of its files.
    fn wait(log: &Path, wanted: &str) {
        let begun = Instant::now();
        loop {
            let text = fs::read_to_string(log).unwrap_or_default();
            if text == wanted {
                return;
            }
            assert!(begun.elapsed() < LONG, "{text:?} is not {wanted:?}");
            thread::sleep(Duration::from_millis(20));
        }
    }

    /// Runs in the bundle. Writes down what happens and ends after the second opening.
    fn child(log: &Path) {
        struct Log(PathBuf);
        impl ApplicationHandler for Log {
            fn resumed(&mut self, _: &ActiveEventLoop) {
                note(&self.0, "resumed");
            }
            fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, _: WindowEvent) {}
        }
        fn note(log: &Path, line: &str) {
            let file = OpenOptions::new().create(true).append(true).open(log);
            writeln!(file.expect("a file"), "{line}").expect("a line");
        }
        let mut event_loop = EventLoop::new().expect("an event loop");
        let times = Arc::new(Mutex::new(0));
        let sink: EventSink = {
            let (log, times) = (log.to_owned(), times.clone());
            Arc::new(move |event| {
                if let PlatformEvent::OpenFiles(files) = event {
                    note(&log, &lines(&files));
                    *times.lock().expect("a panic") += 1;
                }
            })
        };
        install(&sink).expect("the hooks");
        let begun = Instant::now();
        while *times.lock().expect("a panic") < 2 && begun.elapsed() < LONG {
            let step = Some(Duration::from_millis(10));
            event_loop.pump_app_events(step, &mut Log(log.to_owned()));
        }
    }
}
