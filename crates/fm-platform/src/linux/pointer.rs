//! What presses on the strip and the borders mean. No calls into the system.

use std::time::{Duration, Instant};

use winit::window::ResizeDirection;

use super::zone::Zone;
use crate::StripButton;

/// The pointer may move this far during a click, in logical pixels.
pub const SLACK: f64 = 4.0;
/// The value of GTK.
const DOUBLE_CLICK: Duration = Duration::from_millis(400);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Input {
    Moved(f64, f64),
    Left,
    Press,
    Release,
    RightPress,
    RightRelease,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    /// The event is for the program.
    Pass,
    /// Used up, nothing else to do.
    Eat,
    Move,
    Resize(ResizeDirection),
    ToggleMaximized,
    /// The menu of the window.
    Menu,
    Click(StripButton),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Held {
    /// Since here.
    Strip(f64, f64),
    Button(StripButton),
    /// The window manager has the pointer, or the press has done its work.
    Used,
}

#[derive(Debug, Default)]
pub struct Pointer {
    at: (f64, f64),
    held: Option<Held>,
    /// A press on the strip that the next one can make a double click.
    clicked: Option<(Instant, (f64, f64))>,
    menu: bool,
}

impl Pointer {
    /// `slack` is [`SLACK`] in physical pixels.
    pub fn step(&mut self, input: Input, zone: Zone, slack: f64, now: Instant) -> Action {
        match input {
            Input::Moved(x, y) => {
                self.at = (x, y);
                match self.held {
                    // Asking for the move at the press would swallow a double click.
                    Some(Held::Strip(from_x, from_y)) if far((from_x, from_y), self.at, slack) => {
                        self.held = Some(Held::Used);
                        self.clicked = None;
                        Action::Move
                    }
                    // The rest of the program needs to know where the pointer is.
                    _ => Action::Pass,
                }
            }
            // The compositor takes the pointer away while it moves the window.
            Input::Left => {
                self.held = None;
                self.menu = false;
                Action::Pass
            }
            Input::Press => self.press(zone, slack, now),
            Input::Release => match self.held.take() {
                Some(Held::Button(button)) if zone == Zone::Button(button) => Action::Click(button),
                Some(_) => Action::Eat,
                None => Action::Pass,
            },
            Input::RightPress => {
                self.menu = zone == Zone::Strip;
                if self.menu {
                    Action::Menu
                } else {
                    Action::Pass
                }
            }
            Input::RightRelease => {
                if std::mem::take(&mut self.menu) {
                    Action::Eat
                } else {
                    Action::Pass
                }
            }
        }
    }

    fn press(&mut self, zone: Zone, slack: f64, now: Instant) -> Action {
        let clicked = self.clicked.take();
        let (held, action) = match zone {
            Zone::Content => {
                self.held = None;
                return Action::Pass;
            }
            Zone::Button(button) => (Held::Button(button), Action::Eat),
            Zone::Edge(direction) => (Held::Used, Action::Resize(direction)),
            Zone::Strip => {
                let again = clicked.is_some_and(|(at, from)| {
                    now.saturating_duration_since(at) <= DOUBLE_CLICK && !far(from, self.at, slack)
                });
                if again {
                    (Held::Used, Action::ToggleMaximized)
                } else {
                    self.clicked = Some((now, self.at));
                    (Held::Strip(self.at.0, self.at.1), Action::Eat)
                }
            }
        };
        self.held = Some(held);
        action
    }
}

fn far(from: (f64, f64), to: (f64, f64), slack: f64) -> bool {
    (from.0 - to.0).hypot(from.1 - to.1) > slack
}
