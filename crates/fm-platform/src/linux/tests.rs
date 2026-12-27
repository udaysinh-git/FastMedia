use std::env;
use std::io::{BufRead, BufReader, Read};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use winit::application::ApplicationHandler;
use winit::dpi::PhysicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::platform::pump_events::EventLoopExtPumpEvents;
use winit::platform::x11::EventLoopBuilderExtX11;
use winit::window::{ResizeDirection, Window, WindowId};
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT, ChangeWindowAttributesAux, ConnectionExt, EventMask,
    MOTION_NOTIFY_EVENT,
};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;

use super::pointer::{Action, Input, Pointer, SLACK};
use super::zone::{Client, Zone};
use crate::{EventSink, PlatformEvent, StripButton, StripLayout, StripRect, WindowFrame};

const LONG: Duration = Duration::from_secs(20);

fn rect(x: f32, width: f32) -> StripRect {
    StripRect {
        x,
        y: 0.0,
        width,
        height: 40.0,
    }
}

fn strip() -> StripLayout {
    StripLayout {
        height: 40.0,
        buttons: vec![
            (StripButton::Minimize, rect(262.0, 46.0)),
            (StripButton::Maximize, rect(308.0, 46.0)),
            (StripButton::Close, rect(354.0, 46.0)),
        ],
        interactive: vec![rect(10.0, 60.0)],
    }
}

const CLIENT: Client = Client {
    width: 400.0,
    height: 300.0,
    scale: 1.0,
    borders: true,
    full_screen: false,
};

#[test]
fn each_part_of_the_window_has_its_zone() {
    use ResizeDirection::*;
    let edges = [
        (0.0, 0.0, NorthWest),
        (200.0, 2.0, North),
        (399.0, 10.0, NorthEast),
        (0.0, 150.0, West),
        (399.0, 150.0, East),
        (3.0, 290.0, SouthWest),
        (200.0, 299.0, South),
        (390.0, 298.0, SouthEast),
    ];
    let strip = strip();
    for (x, y, direction) in edges {
        assert_eq!(CLIENT.zone(x, y, &strip), Zone::Edge(direction), "{x} {y}");
    }
    let inside = [
        (30.0, 20.0, Zone::Content),
        (100.0, 20.0, Zone::Strip),
        (280.0, 20.0, Zone::Button(StripButton::Minimize)),
        (330.0, 20.0, Zone::Button(StripButton::Maximize)),
        (380.0, 20.0, Zone::Button(StripButton::Close)),
        (100.0, 40.0, Zone::Content),
        (200.0, 150.0, Zone::Content),
    ];
    for (x, y, zone) in inside {
        assert_eq!(CLIENT.zone(x, y, &strip), zone, "{x} {y}");
    }
}

#[test]
fn full_screen_and_the_server_leave_no_borders() {
    let strip = strip();
    let server = Client {
        borders: false,
        ..CLIENT
    };
    assert_eq!(server.zone(200.0, 0.0, &strip), Zone::Strip);
    assert_eq!(server.zone(0.0, 150.0, &strip), Zone::Content);
    let full = Client {
        full_screen: true,
        ..server
    };
    assert_eq!(full.zone(200.0, 0.0, &strip), Zone::Content);
    assert_eq!(
        full.zone(399.0, 0.0, &strip),
        Zone::Button(StripButton::Close)
    );
}

#[test]
fn the_first_strip_has_buttons_on_the_side_of_the_desktop() {
    let close = |on_left, x| CLIENT.zone(x, 20.0, &CLIENT.first_strip(true, on_left));
    assert_eq!(close(true, 20.0), Zone::Button(StripButton::Close));
    assert_eq!(close(true, 380.0), Zone::Strip);
    assert_eq!(close(false, 380.0), Zone::Button(StripButton::Close));
    assert_eq!(close(false, 20.0), Zone::Strip);
    let none = CLIENT.first_strip(false, false);
    assert_eq!(CLIENT.zone(380.0, 20.0, &none), Zone::Strip);
}

#[test]
fn presses_on_the_strip_move_and_maximize() {
    let start = Instant::now();
    let mut pointer = Pointer::default();
    let mut step =
        |input, zone, ms| pointer.step(input, zone, SLACK, start + Duration::from_millis(ms));
    assert_eq!(
        step(Input::Moved(100.0, 20.0), Zone::Strip, 0),
        Action::Pass
    );
    assert_eq!(step(Input::Press, Zone::Strip, 0), Action::Eat);
    assert_eq!(
        step(Input::Moved(102.0, 20.0), Zone::Strip, 9),
        Action::Pass
    );
    assert_eq!(step(Input::Release, Zone::Strip, 50), Action::Eat);
    assert_eq!(
        step(Input::Press, Zone::Strip, 200),
        Action::ToggleMaximized
    );
    assert_eq!(step(Input::Release, Zone::Strip, 250), Action::Eat);
    // The third press begins anew, and a late one is no double click.
    assert_eq!(step(Input::Press, Zone::Strip, 300), Action::Eat);
    assert_eq!(step(Input::Release, Zone::Strip, 350), Action::Eat);
    assert_eq!(step(Input::Press, Zone::Strip, 900), Action::Eat);
    assert_eq!(
        step(Input::Moved(110.0, 20.0), Zone::Strip, 910),
        Action::Move
    );
    assert_eq!(
        step(Input::Moved(120.0, 20.0), Zone::Strip, 920),
        Action::Pass
    );
    assert_eq!(step(Input::Left, Zone::Content, 930), Action::Pass);
    assert_eq!(step(Input::RightPress, Zone::Strip, 940), Action::Menu);
    assert_eq!(step(Input::RightRelease, Zone::Strip, 950), Action::Eat);
}

#[test]
fn a_button_needs_press_and_release() {
    let now = Instant::now();
    let close = Zone::Button(StripButton::Close);
    let mut pointer = Pointer::default();
    let mut step = |input, zone| pointer.step(input, zone, SLACK, now);
    assert_eq!(step(Input::Press, close), Action::Eat);
    assert_eq!(
        step(Input::Release, close),
        Action::Click(StripButton::Close)
    );
    assert_eq!(step(Input::Press, close), Action::Eat);
    assert_eq!(step(Input::Release, Zone::Strip), Action::Eat);
    // Pressed in the picture and released on the button.
    assert_eq!(step(Input::Press, Zone::Content), Action::Pass);
    assert_eq!(step(Input::Release, close), Action::Pass);
    let edge = Zone::Edge(ResizeDirection::East);
    assert_eq!(
        step(Input::Press, edge),
        Action::Resize(ResizeDirection::East)
    );
}

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Runs the test of this name again as a process of its own on a virtual screen.
fn on_virtual_screen(name: &str) {
    let mut server = Command::new("Xvfb")
        .args(["-displayfd", "1", "-screen", "0", "800x600x24"])
        .args(["-nolisten", "tcp"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map(Server)
        .expect("Xvfb is needed");
    let output = server.0.stdout.take().unwrap();
    let (sender, number) = channel();
    thread::spawn(move || {
        let mut line = String::new();
        let _ = BufReader::new(output).read_line(&mut line);
        let _ = sender.send(line);
    });
    let number = number.recv_timeout(LONG).expect("Xvfb does not start");
    let mut test = Command::new(env::current_exe().unwrap())
        .args(["--exact", "--ignored", "--nocapture", name])
        .env("DISPLAY", format!(":{}", number.trim()))
        .env("WINIT_X11_SCALE_FACTOR", "1")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("WAYLAND_SOCKET")
        .stdout(Stdio::piped())
        .spawn()
        .map(Server)
        .unwrap();
    let begun = Instant::now();
    loop {
        if let Some(status) = test.0.try_wait().unwrap() {
            let mut text = String::new();
            let mut output = test.0.stdout.take().unwrap();
            output.read_to_string(&mut text).unwrap();
            // A wrong name would run nothing and succeed.
            assert!(status.success() && text.contains("1 passed"), "{text}");
            return;
        }
        assert!(begun.elapsed() < 3 * LONG, "the test does not end");
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn the_strip_works_in_an_x11_window() {
    on_virtual_screen("system::tests::x11_window");
}

#[derive(Default)]
struct App {
    window: Option<Window>,
    frame: Option<Box<dyn WindowFrame>>,
    sink: Option<EventSink>,
    /// Presses that the frame has left to the program.
    presses: u32,
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let attributes = Window::default_attributes()
            .with_inner_size(PhysicalSize::new(400, 300))
            .with_visible(false);
        let attributes = super::window_attributes(attributes, None);
        let window = event_loop.create_window(attributes).unwrap();
        let mut frame = super::attach_frame(&window, self.sink.as_ref().unwrap()).unwrap();
        assert!(!frame.draws_buttons());
        frame.set_strip(&strip());
        window.set_visible(true);
        (self.window, self.frame) = (Some(window), Some(frame));
    }

    fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let (Some(window), Some(frame)) = (&self.window, &mut self.frame) else {
            return;
        };
        if !frame.event(window, &event) && matches!(event, WindowEvent::MouseInput { .. }) {
            self.presses += 1;
        }
    }
}

/// Plays the user and the window manager.
struct Desktop {
    connection: RustConnection,
    root: u32,
    messages: Vec<(String, [u32; 5])>,
}

impl Desktop {
    fn new() -> Self {
        let (connection, screen) = x11rb::connect(None).unwrap();
        let root = connection.setup().roots[screen].root;
        let listen = ChangeWindowAttributesAux::new().event_mask(EventMask::SUBSTRUCTURE_NOTIFY);
        connection
            .change_window_attributes(root, &listen)
            .unwrap()
            .check()
            .unwrap();
        Self {
            connection,
            root,
            messages: Vec::new(),
        }
    }

    fn input(&self, kind: u8, detail: u8, x: i16, y: i16) {
        self.connection
            .xtest_fake_input(kind, detail, x11rb::CURRENT_TIME, self.root, x, y, 0)
            .unwrap()
            .check()
            .unwrap();
    }

    fn move_to(&self, x: i16, y: i16) {
        self.input(MOTION_NOTIFY_EVENT, 0, x, y);
    }

    fn button(&self, down: bool) {
        let kind = if down {
            BUTTON_PRESS_EVENT
        } else {
            BUTTON_RELEASE_EVENT
        };
        self.input(kind, 1, 0, 0);
    }

    fn has(&mut self, name: &str) -> Option<[u32; 5]> {
        while let Some(event) = self.connection.poll_for_event().unwrap() {
            if let Event::ClientMessage(event) = event
                && event.format == 32
            {
                let name = self.connection.get_atom_name(event.type_).unwrap();
                let name = String::from_utf8(name.reply().unwrap().name).unwrap();
                self.messages.push((name, event.data.as_data32()));
            }
        }
        let mut messages = self.messages.iter();
        messages.find(|(known, _)| known == name).map(|m| m.1)
    }
}

#[test]
#[ignore = "needs a screen, the_strip_works_in_an_x11_window starts it"]
fn x11_window() {
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink: EventSink = {
        let events = events.clone();
        Arc::new(move |event| events.lock().unwrap().push(event))
    };
    let mut event_loop = EventLoop::builder()
        .with_x11()
        .with_any_thread(true)
        .build()
        .unwrap();
    let mut app = App {
        sink: Some(sink),
        ..App::default()
    };
    let mut desktop = Desktop::new();
    let mut until = |app: &mut App, what: &str, done: &mut dyn FnMut(&App) -> bool| {
        let begun = Instant::now();
        while !done(app) {
            assert!(begun.elapsed() < LONG, "no {what}, but {:?}", events.lock());
            event_loop.pump_app_events(Some(Duration::from_millis(10)), app);
        }
    };
    until(&mut app, "window", &mut |app| {
        let window = app.window.as_ref();
        window.is_some_and(|w| w.is_visible() == Some(true))
    });
    let id = app.window.as_ref().unwrap().id();
    let origin = app.window.as_ref().unwrap().inner_position().unwrap();
    let at = |x: i32, y: i32| ((origin.x + x) as i16, (origin.y + y) as i16);
    let told = |event: &PlatformEvent| events.lock().unwrap().contains(event);

    let (x, y) = at(380, 20);
    desktop.move_to(x, y);
    let hover = PlatformEvent::StripHover(id, Some(StripButton::Close));
    until(&mut app, "hover", &mut |_| told(&hover));
    desktop.button(true);
    desktop.button(false);
    let click = PlatformEvent::StripClick(id, StripButton::Close);
    until(&mut app, "click", &mut |_| told(&click));
    assert_eq!(app.presses, 0);

    let (x, y) = at(100, 20);
    desktop.move_to(x, y);
    desktop.button(true);
    desktop.move_to(x + 30, y + 5);
    until(&mut app, "move", &mut |_| {
        // The window manager gets the pointer with the direction "move".
        desktop
            .has("_NET_WM_MOVERESIZE")
            .is_some_and(|data| data[2] == 8)
    });
    desktop.button(false);

    let (x, y) = at(30, 20);
    desktop.move_to(x, y);
    desktop.button(true);
    desktop.button(false);
    until(&mut app, "press", &mut |app| app.presses == 2);

    super::raise(app.window.as_ref().unwrap(), Some("test_TIME1234"));
    until(&mut app, "focus", &mut |_| {
        let data = desktop.has("_NET_ACTIVE_WINDOW");
        data.is_some_and(|data| data[..2] == [1, 1234])
    });
}
