use fm_gpu::Rect;
use winit::dpi::PhysicalPosition;
use winit::event::{DeviceId, ElementState};
use winit::keyboard::KeyCode;

use super::*;

const IMAGE: Contexts = Contexts::IMAGE
    .union(Contexts::VIEWER)
    .union(Contexts::EVERYWHERE);
const VIDEO: Contexts = Contexts::PLAYBACK
    .union(Contexts::VIEWER)
    .union(Contexts::EVERYWHERE);

/// A window that exists only as numbers, with a clock that stands still.
struct Desk {
    router: Router,
    regions: Regions,
    contexts: Contexts,
    menu: bool,
    over_panel: bool,
    start: Instant,
    ms: u64,
}

impl Desk {
    /// All commands of the default keymap exist here.
    fn new(contexts: Contexts) -> Self {
        let mut router = Router::default();
        router.set_keymap(keymap::tests::full());
        Self {
            router,
            regions: Regions {
                canvas: Some(Rect::new(0.0, 32.0, 800.0, 600.0)),
                ..Regions::default()
            },
            contexts,
            menu: false,
            over_panel: false,
            start: Instant::now(),
            ms: 0,
        }
    }

    fn ask(&mut self, ask: impl FnOnce(&mut Router, &RouteCx<'_>) -> Routed) -> Routed {
        ask(
            &mut self.router,
            &RouteCx {
                contexts: self.contexts,
                regions: &self.regions,
                egui_wants_keys: self.menu,
                egui_wants_pointer: self.over_panel,
                scale: 1.0,
                now: self.start + Duration::from_millis(self.ms),
            },
        )
    }

    fn event(&mut self, event: WindowEvent) -> Routed {
        self.ask(|router, cx| router.route(&event, cx))
    }

    fn key(&mut self, logical: Key, code: KeyCode, pressed: bool, repeat: bool) -> Routed {
        let input = KeyInput {
            logical: &logical,
            place: PhysicalKey::Code(code),
            pressed,
            repeat,
        };
        self.ask(|router, cx| router.key(&input, cx))
    }

    fn page_down(&mut self, pressed: bool, repeat: bool) -> Routed {
        let key = Key::Named(NamedKey::PageDown);
        self.key(key, KeyCode::PageDown, pressed, repeat)
    }

    fn move_to(&mut self, x: f64, y: f64) -> Routed {
        self.event(WindowEvent::CursorMoved {
            device_id: DeviceId::dummy(),
            position: PhysicalPosition::new(x, y),
        })
    }

    fn button(&mut self, button: MouseButton, state: ElementState) -> Routed {
        self.event(WindowEvent::MouseInput {
            device_id: DeviceId::dummy(),
            state,
            button,
        })
    }

    fn wheel(&mut self, x: f32, y: f32) -> Routed {
        self.event(WindowEvent::MouseWheel {
            device_id: DeviceId::dummy(),
            delta: MouseScrollDelta::LineDelta(x, y),
            phase: TouchPhase::Moved,
        })
    }

    /// What the window does with gestures that the view leaves alone.
    fn bound(&self, routed: &Routed) -> Vec<String> {
        let events = routed.pointer.iter();
        let commands = events.filter_map(|event| self.router.unhandled(event, self.contexts));
        commands.map(|command| command.to_string()).collect()
    }
}

fn texts(routed: &Routed) -> Vec<String> {
    routed.commands.iter().map(ToString::to_string).collect()
}

fn kinds(routed: &Routed) -> Vec<PointerKind> {
    routed.pointer.iter().map(|event| event.kind).collect()
}

const RELEASE: &str = "(release)";

#[test]
fn a_held_key_repeats_until_it_is_released() {
    let mut desk = Desk::new(IMAGE);
    let first = desk.page_down(true, false);
    assert_eq!(texts(&first), ["nav.next"]);
    assert!(!first.to_egui);
    assert_eq!(desk.router.deadline(), None);
    for _ in 0..3 {
        desk.ms += 33;
        assert_eq!(texts(&desk.page_down(true, true)), ["(repeat) nav.next"]);
    }
    let last = desk.page_down(false, false);
    assert_eq!(texts(&last), [RELEASE]);
    assert!(!last.to_egui);
    assert_eq!(desk.router.deadline(), None);
    // A key that was only tapped was never held.
    desk.page_down(true, false);
    assert_eq!(texts(&desk.page_down(false, false)), [""; 0]);
}

#[test]
fn a_held_key_always_ends() {
    let held = || {
        let mut desk = Desk::new(IMAGE);
        desk.page_down(true, false);
        desk.page_down(true, true);
        desk
    };
    let mut desk = held();
    assert_eq!(texts(&desk.event(WindowEvent::Focused(false))), [RELEASE]);

    let mut desk = held();
    desk.menu = true;
    let routed = desk.page_down(true, true);
    assert_eq!(texts(&routed), [RELEASE]);
    assert!(routed.to_egui);

    let mut desk = held();
    let other = desk.key(Key::Character("l".into()), KeyCode::KeyL, true, false);
    assert_eq!(texts(&other), [RELEASE, "image.rotate_left"]);

    // The release got lost.
    let mut desk = held();
    assert_eq!(
        desk.router.deadline(),
        Some(desk.start + Duration::from_secs(1))
    );
    desk.ms = 999;
    assert_eq!(texts(&desk.ask(Router::tick)), [""; 0]);
    desk.ms = 1000;
    assert_eq!(texts(&desk.ask(Router::tick)), [RELEASE]);
    assert_eq!(desk.router.deadline(), None);
}

#[test]
fn a_repeat_does_not_run_commands_that_take_one_press() {
    let mut desk = Desk::new(IMAGE);
    let f = || Key::Character("f".into());
    assert_eq!(
        texts(&desk.key(f(), KeyCode::KeyF, true, false)),
        ["window.full_screen"]
    );
    let again = desk.key(f(), KeyCode::KeyF, true, true);
    assert_eq!(again, Routed::default());
}

#[test]
fn a_menu_keeps_its_keys() {
    let mut desk = Desk::new(IMAGE);
    desk.menu = true;
    let routed = desk.page_down(true, false);
    assert_eq!(routed, Routed::egui());
    // The menu has closed while the key was still down.
    desk.menu = false;
    assert_eq!(desk.page_down(true, true), Routed::egui());
    assert_eq!(desk.page_down(false, false), Routed::egui());
    assert_eq!(texts(&desk.page_down(true, false)), ["nav.next"]);
}

#[test]
fn an_input_method_keeps_its_keys() {
    let mut desk = Desk::new(IMAGE);
    desk.event(WindowEvent::Ime(Ime::Preedit("k".into(), None)));
    assert_eq!(desk.page_down(true, false), Routed::egui());
    desk.page_down(false, false);
    desk.event(WindowEvent::Ime(Ime::Preedit(String::new(), None)));
    assert_eq!(texts(&desk.page_down(true, false)), ["nav.next"]);
}

#[test]
fn a_key_without_a_command_goes_to_egui() {
    let mut desk = Desk::new(IMAGE);
    let tab = || Key::Named(NamedKey::Tab);
    for pressed in [true, false] {
        let routed = desk.key(tab(), KeyCode::Tab, pressed, false);
        assert_eq!(routed, Routed::egui());
    }
}

#[test]
fn several_commands_travel_as_one_step() {
    let mut desk = Desk::new(IMAGE);
    let right = || Key::Named(NamedKey::ArrowRight);
    let first = desk.key(right(), KeyCode::ArrowRight, true, false);
    assert_eq!(texts(&first), ["(first) view.pan right\nnav.next"]);
    let again = desk.key(right(), KeyCode::ArrowRight, true, true);
    assert_eq!(texts(&again), ["(repeat) view.pan right\nnav.next"]);
}

#[test]
fn a_button_belongs_to_who_got_the_press() {
    use ElementState::{Pressed, Released};
    let left = MouseButton::Left;
    let mut desk = Desk::new(IMAGE);
    desk.move_to(100.0, 100.0);
    desk.over_panel = true;
    assert_eq!(desk.button(left, Pressed), Routed::egui());
    desk.over_panel = false;
    assert_eq!(desk.button(left, Released), Routed::egui());

    assert_eq!(desk.button(left, Pressed), Routed::default());
    desk.over_panel = true;
    let routed = desk.button(left, Released);
    assert_eq!(kinds(&routed), [PointerKind::Click(left)]);
    assert!(!routed.to_egui);

    // The title strip is not part of the canvas.
    desk.over_panel = false;
    desk.move_to(100.0, 10.0);
    assert_eq!(desk.button(left, Pressed), Routed::egui());
}

#[test]
fn a_tap_on_a_panel_is_no_click_on_the_picture() {
    let mut desk = Desk::new(IMAGE);
    let touch = |phase| {
        WindowEvent::Touch(winit::event::Touch {
            device_id: DeviceId::dummy(),
            phase,
            location: PhysicalPosition::new(100.0, 100.0),
            force: None,
            id: 1,
        })
    };
    desk.over_panel = true;
    desk.event(touch(TouchPhase::Started));
    assert_eq!(kinds(&desk.event(touch(TouchPhase::Ended))), []);
    desk.over_panel = false;
    desk.event(touch(TouchPhase::Started));
    let click = PointerKind::Click(MouseButton::Left);
    assert_eq!(kinds(&desk.event(touch(TouchPhase::Ended))), [click]);
}

#[test]
fn a_hold_starts_by_the_timer_and_only_over_pictures() {
    let mut desk = Desk::new(IMAGE);
    desk.move_to(100.0, 100.0);
    desk.button(MouseButton::Left, ElementState::Pressed);
    let due = desk.start + Duration::from_millis(180);
    assert_eq!(desk.router.deadline(), Some(due));
    desk.ms = 180;
    let routed = desk.ask(Router::tick);
    assert_eq!(kinds(&routed), [PointerKind::HoldStart]);
    assert_eq!(routed.pointer[0].time, due);
    assert_eq!(desk.router.deadline(), None);

    let mut desk = Desk::new(VIDEO);
    desk.move_to(100.0, 100.0);
    desk.button(MouseButton::Left, ElementState::Pressed);
    assert_eq!(desk.router.deadline(), None);
}

#[test]
fn a_drag_goes_on_outside_of_the_window() {
    let left = MouseButton::Left;
    let mut desk = Desk::new(IMAGE);
    assert_eq!(kinds(&desk.move_to(10.0, 100.0)), [PointerKind::Move]);
    desk.button(left, ElementState::Pressed);
    desk.move_to(5.0, 100.0);
    let device_id = DeviceId::dummy();
    let left_window = desk.event(WindowEvent::CursorLeft { device_id });
    assert_eq!(kinds(&left_window), []);
    let delta = [-25.0, 0.0];
    assert_eq!(
        kinds(&desk.move_to(-20.0, 100.0)),
        [PointerKind::Drag {
            button: left,
            delta
        }]
    );
    let end = desk.button(left, ElementState::Released);
    assert_eq!(kinds(&end), [PointerKind::DragEnd(left)]);
    assert_eq!(kinds(&desk.move_to(-21.0, 100.0)), [PointerKind::Leave]);
    assert_eq!(kinds(&desk.move_to(-22.0, 100.0)), []);
}

#[test]
fn the_wheel_gives_whole_notches_and_one_command_each_time() {
    let mut desk = Desk::new(IMAGE);
    desk.move_to(100.0, 100.0);
    assert_eq!(desk.wheel(0.0, -0.5), Routed::default());
    let routed = desk.wheel(0.0, -0.5);
    assert_eq!(kinds(&routed), [PointerKind::Wheel { x: 0, y: -1 }]);
    assert_eq!(desk.bound(&routed), ["nav.next"]);
    let routed = desk.wheel(0.0, 3.0);
    assert_eq!(desk.bound(&routed), ["nav.previous"]);
    // winit turns the horizontal axis round.
    let routed = desk.wheel(-1.0, 0.0);
    assert_eq!(kinds(&routed), [PointerKind::Wheel { x: 1, y: 0 }]);
    assert_eq!(desk.bound(&routed), ["view.pan right"]);

    desk.contexts = VIDEO;
    let routed = desk.wheel(0.0, 1.0);
    assert_eq!(desk.bound(&routed), ["playback.volume step"]);
    desk.over_panel = true;
    assert_eq!(desk.wheel(0.0, 1.0), Routed::egui());
}

#[test]
fn side_buttons_work_over_the_grid() {
    let mut desk = Desk::new(Contexts::BROWSER | Contexts::EVERYWHERE);
    desk.over_panel = true;
    desk.move_to(100.0, 100.0);
    let routed = desk.button(MouseButton::Back, ElementState::Pressed);
    assert_eq!(desk.bound(&routed), ["browse.back"]);
    let routed = desk.button(MouseButton::Back, ElementState::Released);
    assert_eq!(routed, Routed::default());
    desk.menu = true;
    let routed = desk.button(MouseButton::Back, ElementState::Pressed);
    assert_eq!(routed, Routed::egui());
}

#[test]
fn a_second_click_goes_to_full_screen() {
    let left = MouseButton::Left;
    let mut desk = Desk::new(IMAGE);
    desk.move_to(100.0, 100.0);
    let mut commands = Vec::new();
    for _ in 0..2 {
        desk.button(left, ElementState::Pressed);
        desk.ms += 60;
        let routed = desk.button(left, ElementState::Released);
        commands.extend(desk.bound(&routed));
        desk.ms += 60;
    }
    assert_eq!(commands, ["window.full_screen"]);
}

/// The defaults as they are today, with the commands that exist.
#[test]
fn the_standard_keys_work_without_a_key_file() {
    let mut desk = Desk::new(IMAGE);
    desk.router = Router::default();
    let esc = desk.key(Key::Named(NamedKey::Escape), KeyCode::Escape, true, false);
    assert_eq!(texts(&esc), ["window.back"]);
}
