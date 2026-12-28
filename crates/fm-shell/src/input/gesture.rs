//! Tells click, hold and drag apart by the times of the events, UI spec section 9. Reads no clock.

use fm_core::tune;
use std::time::{Duration, Instant};

use winit::event::MouseButton;
use winit::keyboard::ModifiersState;

use crate::media::{PointerEvent, PointerKind};

/// Logical pixels before a press becomes a drag, and between the clicks of a double click.
const SLOP: f32 = 4.0;
/// Fingers are less steady.
const TOUCH_SLOP: f32 = 10.0;
/// winit does not tell the setting of the system. This is the default of Windows and macOS.
const DOUBLE_CLICK: Duration = Duration::from_millis(500);
const LONG_TOUCH: Duration = Duration::from_millis(500);

/// Where and when something happened.
#[derive(Clone, Copy, Debug)]
pub struct At {
    /// Physical pixels of the window.
    pub position: [f32; 2],
    pub modifiers: ModifiersState,
    pub time: Instant,
    /// Physical pixels per logical pixel.
    pub scale: f32,
}

/// Makes gestures of the buttons, the pointer and the fingers of one window. Every call adds what
/// has become certain by then to `out`.
#[derive(Debug, Default)]
pub struct Gestures {
    /// Buttons that are down, each with its own gesture.
    presses: Vec<Press>,
    last_click: Option<LastClick>,
    fingers: Vec<Finger>,
    /// The first finger, as long as it can become a tap.
    tap: Option<Instant>,
}

#[derive(Debug)]
struct Press {
    button: MouseButton,
    since: Instant,
    origin: [f32; 2],
    last: [f32; 2],
    may_hold: bool,
    phase: Phase,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Phase {
    Open,
    Hold,
    Drag,
}

#[derive(Debug)]
struct LastClick {
    button: MouseButton,
    /// Of the press.
    time: Instant,
    position: [f32; 2],
}

#[derive(Debug)]
struct Finger {
    id: u64,
    position: [f32; 2],
}

impl At {
    fn event(&self, kind: PointerKind) -> PointerEvent {
        self.event_at(self.position, kind)
    }

    fn event_at(&self, position: [f32; 2], kind: PointerKind) -> PointerEvent {
        PointerEvent {
            kind,
            position,
            modifiers: self.modifiers,
            time: self.time,
        }
    }
}

impl Gestures {
    /// A button of the mouse is down.
    pub fn is_pressed(&self) -> bool {
        !self.presses.is_empty()
    }

    /// The buttons that are down belong to somebody else from now on.
    pub fn forget_presses(&mut self) {
        self.presses.clear();
    }

    /// `may_hold` is for contexts in which a hold means something. Without it the button can also
    /// start a drag after a rest.
    pub fn press(
        &mut self,
        button: MouseButton,
        may_hold: bool,
        at: &At,
        out: &mut Vec<PointerEvent>,
    ) {
        self.tick(at, out);
        // The side buttons know no other gesture, so they need not wait for the release.
        if matches!(button, MouseButton::Back | MouseButton::Forward) {
            out.push(at.event(PointerKind::Click(button)));
            return;
        }
        // The release got lost.
        self.presses.retain(|press| press.button != button);
        self.presses.push(Press {
            button,
            since: at.time,
            origin: at.position,
            last: at.position,
            may_hold: may_hold && button == MouseButton::Left,
            phase: Phase::Open,
        });
    }

    pub fn moved(&mut self, at: &At, out: &mut Vec<PointerEvent>) {
        // A press that had rested long enough before this movement is a hold.
        self.tick(at, out);
        for press in &mut self.presses {
            let last = std::mem::replace(&mut press.last, at.position);
            let button = press.button;
            match press.phase {
                Phase::Open if is_far(press.origin, at, SLOP) => {
                    press.phase = Phase::Drag;
                    out.push(at.event_at(press.origin, PointerKind::DragStart(button)));
                    let delta = minus(at.position, press.origin);
                    out.push(at.event(PointerKind::Drag { button, delta }));
                }
                Phase::Open => {}
                Phase::Hold => out.push(at.event(PointerKind::HoldMove)),
                Phase::Drag => {
                    let delta = minus(at.position, last);
                    out.push(at.event(PointerKind::Drag { button, delta }));
                }
            }
        }
    }

    pub fn release(&mut self, button: MouseButton, at: &At, out: &mut Vec<PointerEvent>) {
        self.tick(at, out);
        let index = self.presses.iter().position(|press| press.button == button);
        let Some(press) = index.map(|index| self.presses.remove(index)) else {
            return;
        };
        match press.phase {
            Phase::Open => self.click(button, press.since, SLOP, at, out),
            Phase::Hold => out.push(at.event(PointerKind::HoldEnd)),
            Phase::Drag => out.push(at.event(PointerKind::DragEnd(button))),
        }
    }

    /// The window lost the focus or the pointer. Holds and drags end, and nothing is clicked.
    pub fn cancel(&mut self, at: &At, out: &mut Vec<PointerEvent>) {
        for press in self.presses.drain(..) {
            match press.phase {
                Phase::Open => {}
                Phase::Hold => out.push(at.event(PointerKind::HoldEnd)),
                Phase::Drag => out.push(at.event(PointerKind::DragEnd(press.button))),
            }
        }
        self.last_click = None;
        self.fingers.clear();
        self.tap = None;
    }

    /// When a rest becomes a gesture without another event.
    pub fn deadline(&self) -> Option<Instant> {
        let holds = self.presses.iter().filter_map(Press::hold_at);
        holds.chain(self.tap.map(|since| since + LONG_TOUCH)).min()
    }

    /// `at.position` does not matter: the pointer has not moved.
    pub fn tick(&mut self, at: &At, out: &mut Vec<PointerEvent>) {
        for press in &mut self.presses {
            if press.hold_at().is_some_and(|due| due <= at.time) {
                press.phase = Phase::Hold;
                out.push(at.event_at(press.last, PointerKind::HoldStart));
            }
        }
        if self
            .tap
            .take_if(|since| *since + LONG_TOUCH <= at.time)
            .is_some()
            && let Some(finger) = self.fingers.first()
        {
            // Opens the menu.
            let click = PointerKind::Click(MouseButton::Right);
            out.push(at.event_at(finger.position, click));
        }
    }

    pub fn touch_start(&mut self, id: u64, at: &At, out: &mut Vec<PointerEvent>) {
        self.tick(at, out);
        self.fingers.retain(|finger| finger.id != id);
        self.tap = self.fingers.is_empty().then_some(at.time);
        self.fingers.push(Finger {
            id,
            position: at.position,
        });
    }

    /// One finger scrolls, two also pinch. That is what a trackpad sends, so a view needs to know
    /// one of them only.
    pub fn touch_move(&mut self, id: u64, at: &At, out: &mut Vec<PointerEvent>) {
        self.tick(at, out);
        let Some(index) = self.fingers.iter().position(|finger| finger.id == id) else {
            return;
        };
        if self.tap.is_some() && !is_far(self.fingers[index].position, at, TOUCH_SLOP) {
            return;
        }
        self.tap = None;
        let (centre, spread) = self.span();
        self.fingers[index].position = at.position;
        let (new_centre, new_spread) = self.span();
        let delta = minus(new_centre, centre);
        if delta != [0.0; 2] {
            out.push(at.event_at(new_centre, PointerKind::Scroll { delta }));
        }
        if spread > 0.0 && new_spread > 0.0 && spread != new_spread {
            let factor = new_spread / spread;
            out.push(at.event_at(new_centre, PointerKind::Pinch { factor }));
        }
    }

    /// `at.position` is where the finger left the screen.
    pub fn touch_end(&mut self, id: u64, at: &At, out: &mut Vec<PointerEvent>) {
        self.tick(at, out);
        let had_fingers = !self.fingers.is_empty();
        self.fingers.retain(|finger| finger.id != id);
        if let Some(since) = self.tap.take() {
            self.click(MouseButton::Left, since, 3.0 * TOUCH_SLOP, at, out);
        } else if had_fingers && self.fingers.is_empty() {
            out.push(at.event(PointerKind::FingersUp));
        }
    }

    /// Centre of the fingers, and their mean distance from it.
    fn span(&self) -> ([f32; 2], f32) {
        let count = self.fingers.len().max(1) as f32;
        let sum = |axis: usize| {
            let along = self.fingers.iter().map(|finger| finger.position[axis]);
            along.sum::<f32>() / count
        };
        let centre = [sum(0), sum(1)];
        let distances = self.fingers.iter().map(|finger| {
            let [x, y] = minus(finger.position, centre);
            x.hypot(y)
        });
        (centre, distances.sum::<f32>() / count)
    }

    fn click(
        &mut self,
        button: MouseButton,
        pressed: Instant,
        slop: f32,
        at: &At,
        out: &mut Vec<PointerEvent>,
    ) {
        out.push(at.event(PointerKind::Click(button)));
        let is_second = self.last_click.take().is_some_and(|last| {
            last.button == button
                && pressed.saturating_duration_since(last.time) <= double_click()
                && !is_far(last.position, at, slop)
        });
        if is_second {
            out.push(at.event(PointerKind::DoubleClick(button)));
        } else {
            self.last_click = Some(LastClick {
                button,
                time: pressed,
                position: at.position,
            });
        }
    }
}

/// The time of the settings, or that of the system.
pub(crate) fn double_click() -> Duration {
    if tune::DOUBLE_CLICK.is_on() {
        return tune::DOUBLE_CLICK.millis();
    }
    fm_platform::double_click_time().unwrap_or(DOUBLE_CLICK)
}

impl Press {
    fn hold_at(&self) -> Option<Instant> {
        (self.may_hold && self.phase == Phase::Open).then(|| self.since + tune::HOLD.millis())
    }
}

fn minus(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    [a[0] - b[0], a[1] - b[1]]
}

fn is_far(from: [f32; 2], at: &At, slop: f32) -> bool {
    let [x, y] = minus(at.position, from);
    x.hypot(y) >= slop * at.scale
}

/// Adds up the fractions of a notch that fine wheels send.
#[derive(Debug, Default)]
pub struct Wheel {
    rest: [f32; 2],
    last: Option<Instant>,
}

impl Wheel {
    /// A part of a notch is forgotten after this time.
    const FORGET: Duration = Duration::from_secs(1);

    /// Takes the movement in notches and returns the whole ones.
    pub fn add(&mut self, delta: [f32; 2], now: Instant) -> [i32; 2] {
        let last = self.last.replace(now);
        if last.is_none_or(|last| now.saturating_duration_since(last) > Self::FORGET) {
            self.rest = [0.0; 2];
        }
        let mut whole = [0; 2];
        for axis in 0..2 {
            let rest = &mut self.rest[axis];
            if *rest * delta[axis] < 0.0 {
                *rest = 0.0;
            }
            *rest += delta[axis];
            // Three thirds are a little less than one.
            let notches = (*rest + rest.signum() * 0.001).trunc();
            *rest -= notches;
            whole[axis] = notches as i32;
        }
        whole
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEFT: MouseButton = MouseButton::Left;

    /// Feeds events with made up times.
    struct Hand {
        gestures: Gestures,
        start: Instant,
        scale: f32,
        out: Vec<PointerEvent>,
    }

    impl Hand {
        fn new() -> Self {
            Self {
                gestures: Gestures::default(),
                start: Instant::now(),
                scale: 1.0,
                out: Vec::new(),
            }
        }

        fn at(&self, ms: u64, position: [f32; 2]) -> At {
            At {
                position,
                modifiers: ModifiersState::empty(),
                time: self.start + Duration::from_millis(ms),
                scale: self.scale,
            }
        }

        fn press(&mut self, button: MouseButton, ms: u64, x: f32) {
            let at = self.at(ms, [x, 0.0]);
            self.gestures.press(button, true, &at, &mut self.out);
        }

        fn moved(&mut self, ms: u64, x: f32) {
            let at = self.at(ms, [x, 0.0]);
            self.gestures.moved(&at, &mut self.out);
        }

        fn release(&mut self, button: MouseButton, ms: u64, x: f32) {
            let at = self.at(ms, [x, 0.0]);
            self.gestures.release(button, &at, &mut self.out);
        }

        fn tick(&mut self, ms: u64) {
            let at = self.at(ms, [0.0; 2]);
            self.gestures.tick(&at, &mut self.out);
        }

        fn deadline(&self) -> Option<u64> {
            let due = self.gestures.deadline()?;
            Some((due - self.start).as_millis() as u64)
        }

        fn kinds(&mut self) -> Vec<PointerKind> {
            self.out.drain(..).map(|event| event.kind).collect()
        }
    }

    fn drag(x: f32) -> PointerKind {
        PointerKind::Drag {
            button: LEFT,
            delta: [x, 0.0],
        }
    }

    #[test]
    fn a_press_that_the_system_took_does_nothing_more() {
        let mut hand = Hand::new();
        hand.press(LEFT, 0, 10.0);
        hand.moved(20, 30.0);
        assert_eq!(hand.kinds().len(), 2);
        hand.gestures.forget_presses();
        assert!(!hand.gestures.is_pressed());
        hand.moved(40, 50.0);
        hand.release(LEFT, 60, 50.0);
        assert_eq!(hand.kinds(), []);
    }

    #[test]
    fn a_short_press_is_a_click() {
        let mut hand = Hand::new();
        hand.press(LEFT, 0, 10.0);
        hand.moved(50, 13.0);
        assert_eq!(hand.kinds(), []);
        hand.release(LEFT, 179, 13.0);
        assert_eq!(hand.kinds(), [PointerKind::Click(LEFT)]);
        assert_eq!(hand.deadline(), None);
    }

    #[test]
    fn a_rest_of_180_ms_is_a_hold() {
        let mut hand = Hand::new();
        hand.press(LEFT, 0, 10.0);
        assert_eq!(hand.deadline(), Some(180));
        hand.tick(179);
        assert_eq!(hand.kinds(), []);
        hand.tick(180);
        assert_eq!(hand.out[0].position, [10.0, 0.0]);
        assert_eq!(hand.deadline(), None);
        // It stays a hold, however far it goes.
        hand.moved(200, 90.0);
        hand.release(LEFT, 210, 90.0);
        assert_eq!(
            hand.kinds(),
            [
                PointerKind::HoldStart,
                PointerKind::HoldMove,
                PointerKind::HoldEnd
            ]
        );
    }

    #[test]
    fn a_late_timer_does_not_change_the_result() {
        let mut hand = Hand::new();
        hand.press(LEFT, 0, 10.0);
        hand.moved(300, 90.0);
        assert_eq!(
            hand.kinds(),
            [PointerKind::HoldStart, PointerKind::HoldMove]
        );
        hand.release(LEFT, 310, 90.0);
        hand.kinds();
        hand.press(LEFT, 400, 10.0);
        hand.release(LEFT, 600, 10.0);
        assert_eq!(hand.kinds(), [PointerKind::HoldStart, PointerKind::HoldEnd]);
    }

    #[test]
    fn a_movement_of_4_px_is_a_drag_and_loses_nothing() {
        let mut hand = Hand::new();
        hand.press(LEFT, 0, 10.0);
        hand.moved(20, 13.9);
        assert_eq!(hand.kinds(), []);
        hand.moved(30, 14.0);
        assert_eq!(hand.out[0].position, [10.0, 0.0]);
        hand.moved(500, 20.0);
        hand.release(LEFT, 510, 20.0);
        assert_eq!(
            hand.kinds(),
            [
                PointerKind::DragStart(LEFT),
                drag(4.0),
                drag(6.0),
                PointerKind::DragEnd(LEFT)
            ]
        );
    }

    #[test]
    fn limits_are_logical_pixels() {
        let mut hand = Hand::new();
        hand.scale = 2.0;
        hand.press(LEFT, 0, 0.0);
        hand.moved(10, 7.9);
        assert_eq!(hand.kinds(), []);
        hand.moved(20, 8.0);
        assert_eq!(hand.kinds()[0], PointerKind::DragStart(LEFT));
    }

    #[test]
    fn only_the_left_button_holds() {
        let mut hand = Hand::new();
        hand.press(MouseButton::Right, 0, 0.0);
        assert_eq!(hand.deadline(), None);
        hand.release(MouseButton::Right, 900, 1.0);
        assert_eq!(hand.kinds(), [PointerKind::Click(MouseButton::Right)]);

        // Over a video the left button moves the window, also after a rest.
        let at = hand.at(1000, [0.0; 2]);
        hand.gestures.press(LEFT, false, &at, &mut hand.out);
        assert_eq!(hand.deadline(), None);
        hand.moved(2000, 5.0);
        assert_eq!(hand.kinds(), [PointerKind::DragStart(LEFT), drag(5.0)]);
    }

    #[test]
    fn a_double_click_follows_the_second_click() {
        let click = PointerKind::Click(LEFT);
        let double = PointerKind::DoubleClick(LEFT);
        let mut hand = Hand::new();
        for ms in [0, 200, 400, 1200] {
            hand.press(LEFT, ms, 10.0);
            hand.release(LEFT, ms + 50, 10.0);
        }
        // The third is the first of the next pair, and the fourth comes too late for it.
        assert_eq!(hand.kinds(), [click, click, double, click, click]);
        hand.press(LEFT, 1300, 30.0);
        hand.release(LEFT, 1350, 30.0);
        assert_eq!(hand.kinds(), [click], "too far away");
        hand.press(MouseButton::Middle, 1400, 30.0);
        hand.release(MouseButton::Middle, 1450, 30.0);
        assert_eq!(hand.kinds(), [PointerKind::Click(MouseButton::Middle)]);
    }

    #[test]
    fn side_buttons_act_at_once_and_every_time() {
        let back = MouseButton::Back;
        let mut hand = Hand::new();
        for ms in [0, 60, 120] {
            hand.press(back, ms, ms as f32);
            hand.release(back, ms + 30, 900.0);
        }
        assert_eq!(hand.kinds(), [PointerKind::Click(back); 3]);
    }

    #[test]
    fn losing_the_window_ends_everything_without_a_click() {
        let mut hand = Hand::new();
        hand.press(LEFT, 0, 0.0);
        let at = hand.at(20, [0.0; 2]);
        hand.gestures.cancel(&at, &mut hand.out);
        hand.release(LEFT, 30, 0.0);
        assert_eq!(hand.kinds(), []);

        hand.press(LEFT, 100, 0.0);
        hand.moved(110, 50.0);
        hand.kinds();
        let at = hand.at(120, [50.0, 0.0]);
        hand.gestures.cancel(&at, &mut hand.out);
        assert_eq!(hand.kinds(), [PointerKind::DragEnd(LEFT)]);
        assert!(!hand.gestures.is_pressed());
    }

    #[test]
    fn fingers_tap_scroll_and_pinch() {
        let mut hand = Hand::new();
        let mut touch = |ms, id, phase: u8, position| {
            let at = hand.at(ms, position);
            match phase {
                0 => hand.gestures.touch_start(id, &at, &mut hand.out),
                1 => hand.gestures.touch_move(id, &at, &mut hand.out),
                _ => hand.gestures.touch_end(id, &at, &mut hand.out),
            }
            hand.kinds()
        };
        touch(0, 1, 0, [100.0, 0.0]);
        assert_eq!(touch(20, 1, 1, [105.0, 0.0]), []);
        assert_eq!(touch(50, 1, 2, [105.0, 0.0]), [PointerKind::Click(LEFT)]);

        touch(1000, 2, 0, [100.0, 0.0]);
        let delta = [-20.0, 0.0];
        assert_eq!(
            touch(1020, 2, 1, [80.0, 0.0]),
            [PointerKind::Scroll { delta }]
        );
        assert_eq!(touch(1100, 3, 0, [120.0, 0.0]), []);
        assert_eq!(
            touch(1120, 3, 1, [160.0, 0.0]),
            [
                PointerKind::Scroll { delta: [20.0, 0.0] },
                PointerKind::Pinch { factor: 2.0 }
            ]
        );
        assert_eq!(touch(1130, 2, 2, [80.0, 0.0]), []);
        assert_eq!(touch(1140, 3, 2, [160.0, 0.0]), [PointerKind::FingersUp]);
        assert_eq!(touch(1150, 3, 2, [160.0, 0.0]), [], "it is gone already");
    }

    #[test]
    fn a_long_touch_opens_the_menu() {
        let mut hand = Hand::new();
        let at = hand.at(0, [30.0, 0.0]);
        hand.gestures.touch_start(1, &at, &mut hand.out);
        assert_eq!(hand.deadline(), Some(500));
        hand.tick(500);
        assert_eq!(hand.out[0].position, [30.0, 0.0]);
        let at = hand.at(600, [30.0, 0.0]);
        hand.gestures.touch_end(1, &at, &mut hand.out);
        assert_eq!(
            hand.kinds(),
            [
                PointerKind::Click(MouseButton::Right),
                PointerKind::FingersUp
            ]
        );
        assert_eq!(hand.deadline(), None);
    }

    #[test]
    fn parts_of_a_notch_add_up() {
        let start = Instant::now();
        let mut wheel = Wheel::default();
        let mut turn = |ms, y| wheel.add([0.0, y], start + Duration::from_millis(ms))[1];
        let third = 1.0 / 3.0;
        assert_eq!(
            [turn(0, third), turn(10, third), turn(20, third)],
            [0, 0, 1]
        );
        assert_eq!(turn(30, -1.0), -1);
        assert_eq!(turn(40, 2.5), 2);
        assert_eq!(turn(50, -0.5), 0, "the other direction starts anew");
        assert_eq!(turn(60, -0.5), -1);
        assert_eq!(turn(70, 0.6), 0);
        assert_eq!(turn(2000, 0.6), 0, "forgotten after a second");
    }
}
