//! From winit events to commands, 03 section 6.

pub mod chord;
pub(crate) mod edit;
pub mod gesture;
pub mod keymap;
pub(crate) mod step;

use std::sync::Arc;
use std::time::{Duration, Instant};

use winit::event::{Ime, KeyEvent, MouseButton, MouseScrollDelta, TouchPhase, WindowEvent};
use winit::keyboard::{Key, ModifiersState, NamedKey, PhysicalKey};

use crate::commands::{Command, Contexts, Repeat};
use crate::media::{PointerEvent, PointerKind};
use crate::screen::Regions;

pub(crate) use chord::Heard;
pub use chord::{Chord, Mods, Trigger};
use gesture::{At, Gestures, Wheel};
pub use keymap::{Keymap, Problem, ProblemKind};

/// A held key that is silent for so long was released and nobody told us. Longer than the slowest
/// repeat rate that Windows offers.
const LOST_RELEASE: Duration = Duration::from_secs(1);

/// Decides who gets an event, 03 section 6. One per window.
///
/// The loop calls it for every event of the window except redraw, resize and close, on the
/// interface thread. The title strip has had its turn before that.
#[derive(Debug, Default)]
pub struct Router {
    /// `None` for the defaults, which are read with the first input.
    keymap: Option<Arc<Keymap>>,
    modifiers: ModifiersState,
    /// An input method is composing a character.
    composing: bool,
    /// Keys whose press became a command. egui does not get their release either.
    taken: Vec<PhysicalKey>,
    held: Option<Held>,
    gestures: Gestures,
    wheel: Wheel,
    /// Buttons whose press went to egui.
    lent: Vec<MouseButton>,
    position: Option<[f32; 2]>,
    /// The last movement was over the canvas.
    over_canvas: bool,
}

/// The key that repeats.
#[derive(Clone, Copy, Debug)]
struct Held {
    key: PhysicalKey,
    /// Its last repeat.
    seen: Instant,
}

/// What the router has to know about the window.
pub struct RouteCx<'a> {
    /// From `MediaView::contexts`, the mode and the open tool.
    pub contexts: Contexts,
    /// Of the last pass of egui.
    pub regions: &'a Regions,
    /// A menu, dialog or text field is active, or the pointer is over a panel.
    pub egui_wants_keys: bool,
    pub egui_wants_pointer: bool,
    /// Physical pixels per logical pixel.
    pub scale: f32,
    pub now: Instant,
}

/// Who gets the event. The loop serves the fields from top to bottom.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Routed {
    pub to_egui: bool,
    /// For `MediaView::pointer`. When the view answers `Handled::No`, the loop asks
    /// [`Router::unhandled`] for a binding.
    pub pointer: Vec<PointerEvent>,
    pub commands: Vec<Command>,
}

/// The parts of a key event that count. Tests cannot build the one of winit.
struct KeyInput<'a> {
    logical: &'a Key,
    place: PhysicalKey,
    pressed: bool,
    repeat: bool,
}

impl Routed {
    fn egui() -> Self {
        Self {
            to_egui: true,
            ..Self::default()
        }
    }
}

impl Router {
    /// Replaces the keys, after the start and when the user has changed one.
    pub fn set_keymap(&mut self, keymap: Arc<Keymap>) {
        self.keymap = Some(keymap);
    }

    pub fn route(&mut self, event: &WindowEvent, cx: &RouteCx<'_>) -> Routed {
        match event {
            WindowEvent::ModifiersChanged(modifiers) => {
                self.modifiers = modifiers.state();
                Routed::egui()
            }
            WindowEvent::Ime(ime) => {
                self.composing = matches!(ime, Ime::Preedit(text, _) if !text.is_empty());
                Routed::egui()
            }
            // Presses that winit makes up for keys that were down before the window had the focus.
            WindowEvent::KeyboardInput {
                event,
                is_synthetic: true,
                ..
            } if event.state.is_pressed() => Routed::egui(),
            WindowEvent::KeyboardInput { event, .. } => {
                let KeyEvent {
                    logical_key,
                    physical_key,
                    state,
                    repeat,
                    ..
                } = event;
                let input = KeyInput {
                    logical: logical_key,
                    place: *physical_key,
                    pressed: state.is_pressed(),
                    repeat: *repeat,
                };
                self.key(&input, cx)
            }
            WindowEvent::Focused(false) => {
                let mut routed = Routed::egui();
                self.let_go(&mut routed);
                self.taken.clear();
                self.lent.clear();
                self.composing = false;
                let at = self.at(cx);
                self.gestures.cancel(&at, &mut routed.pointer);
                routed
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.position = Some([position.x as f32, position.y as f32]);
                self.moved(cx)
            }
            WindowEvent::CursorLeft { .. } => {
                let mut routed = Routed::egui();
                // A drag goes on outside of the window.
                if !self.gestures.is_pressed() {
                    self.leave(cx, &mut routed);
                }
                routed
            }
            WindowEvent::MouseInput { state, button, .. } if state.is_pressed() => {
                self.press(*button, cx)
            }
            WindowEvent::MouseInput { button, .. } => self.release(*button, cx),
            WindowEvent::MouseWheel { delta, .. } => self.wheel(*delta, cx),
            WindowEvent::PinchGesture { delta, .. } => {
                if !self.hits_canvas(cx) {
                    return Routed::egui();
                }
                let mut routed = Routed::default();
                let factor = 1.0 + *delta as f32;
                // winit warns that it can be NaN.
                if factor > 0.0 && factor != 1.0 {
                    self.push(PointerKind::Pinch { factor }, cx, &mut routed);
                }
                routed
            }
            WindowEvent::Touch(touch) => {
                let mut routed = Routed::egui();
                let at = At {
                    position: [touch.location.x as f32, touch.location.y as f32],
                    ..self.at(cx)
                };
                let out = &mut routed.pointer;
                match touch.phase {
                    TouchPhase::Started => {
                        if !cx.egui_wants_pointer && is_on_canvas(at.position, cx) {
                            self.gestures.touch_start(touch.id, &at, out);
                        }
                    }
                    TouchPhase::Moved => self.gestures.touch_move(touch.id, &at, out),
                    TouchPhase::Ended => self.gestures.touch_end(touch.id, &at, out),
                    TouchPhase::Cancelled => self.gestures.cancel(&at, out),
                }
                routed
            }
            _ => Routed::egui(),
        }
    }

    /// The command bound to a gesture that no view took.
    pub fn unhandled(&self, event: &PointerEvent, contexts: Contexts) -> Option<Command> {
        let trigger = match event.kind {
            PointerKind::Click(button) => Trigger::button(button)?,
            PointerKind::DoubleClick(MouseButton::Left) => Trigger::DoubleClick,
            PointerKind::HoldStart => Trigger::Hold,
            PointerKind::Wheel { y: 1.., .. } => Trigger::WheelUp,
            PointerKind::Wheel { y: ..=-1, .. } => Trigger::WheelDown,
            PointerKind::Wheel { x: 1.., .. } => Trigger::WheelRight,
            PointerKind::Wheel { x: ..=-1, .. } => Trigger::WheelLeft,
            _ => return None,
        };
        let chord = Chord::new(Mods::new(event.modifiers), trigger);
        step::first(&self.keymap().find(contexts, &[chord]))
    }

    /// The command of a key.
    #[cfg(feature = "automation")]
    pub(crate) fn meaning(&self, chord: Chord, contexts: Contexts) -> Option<Command> {
        step::first(&self.keymap().find(contexts, &[chord]))
    }

    /// When the router has to be asked again without an event, for example to start a hold.
    pub fn deadline(&self) -> Option<Instant> {
        let lost = self.held.map(|held| held.seen + LOST_RELEASE);
        self.gestures.deadline().into_iter().chain(lost).min()
    }

    /// Call it when the deadline has passed.
    pub fn tick(&mut self, cx: &RouteCx<'_>) -> Routed {
        let mut routed = Routed::default();
        if self
            .held
            .is_some_and(|held| held.seen + LOST_RELEASE <= cx.now)
        {
            self.let_go(&mut routed);
        }
        let at = self.at(cx);
        self.gestures.tick(&at, &mut routed.pointer);
        routed
    }

    /// What a key means for the field that waits for one. `None` for a key that is let go and for
    /// a modifier.
    pub(crate) fn hear(&mut self, event: &KeyEvent) -> Option<Heard> {
        self.let_go(&mut Routed::default());
        if !event.state.is_pressed() {
            self.taken.retain(|key| *key != event.physical_key);
        }
        if !event.state.is_pressed() || event.repeat {
            return None;
        }
        let mods = Mods::new(self.modifiers);
        Heard::new(&event.logical_key, event.physical_key, mods)
    }

    /// The system has taken the pointer, and the release may never come.
    pub(crate) fn forget_presses(&mut self) {
        self.gestures.forget_presses();
    }

    pub(crate) fn modifiers(&self) -> ModifiersState {
        self.modifiers
    }

    pub(crate) fn keymap(&self) -> Arc<Keymap> {
        self.keymap.clone().unwrap_or_else(Keymap::standard)
    }

    fn key(&mut self, input: &KeyInput<'_>, cx: &RouteCx<'_>) -> Routed {
        let mut routed = Routed::default();
        let key = input.place;
        if !input.pressed {
            if self.held.is_some_and(|held| held.key == key) {
                self.let_go(&mut routed);
            }
            let taken = self.taken.iter().position(|taken| *taken == key);
            routed.to_egui = taken.map(|index| self.taken.swap_remove(index)).is_none();
            return routed;
        }
        let composing = self.composing || *input.logical == Key::Named(NamedKey::Process);
        // A key that is still down from a dialog does nothing after the dialog has closed.
        let foreign = input.repeat && !self.taken.contains(&key);
        if cx.egui_wants_keys || composing || foreign {
            self.let_go(&mut routed);
            routed.to_egui = true;
            return routed;
        }
        let keymap = self.keymap();
        let chords = Chord::of_key(input.logical, key, Mods::new(self.modifiers));
        let mut found = keymap.find(cx.contexts, &chords);
        if input.repeat {
            // Not those behind a command that takes a press only once.
            let repeating = found.iter().take_while(|one| one.repeat == Repeat::Allowed);
            found.truncate(repeating.count());
            if found.is_empty() {
                self.let_go(&mut routed);
            } else {
                routed.commands.push(step::repeat(&found));
                self.held = Some(Held { key, seen: cx.now });
            }
            return routed;
        }
        // Only the last key repeats.
        self.let_go(&mut routed);
        match step::first(&found) {
            Some(command) => {
                routed.commands.push(command);
                if !self.taken.contains(&key) {
                    self.taken.push(key);
                }
            }
            None => routed.to_egui = true,
        }
        routed
    }

    /// Ends the repetition, if there is one. Everything that takes a key away from the commands
    /// comes through here.
    fn let_go(&mut self, routed: &mut Routed) {
        if self.held.take().is_some() {
            routed.commands.push(step::release());
        }
    }

    fn moved(&mut self, cx: &RouteCx<'_>) -> Routed {
        // egui always learns where the pointer is, or it could not tell when it is over a panel.
        let mut routed = Routed::egui();
        let at = self.at(cx);
        if self.gestures.is_pressed() {
            self.gestures.moved(&at, &mut routed.pointer);
        } else if self.hits_canvas(cx) {
            self.over_canvas = true;
            routed.pointer.push(event(&at, PointerKind::Move));
        } else {
            self.leave(cx, &mut routed);
        }
        routed
    }

    fn leave(&mut self, cx: &RouteCx<'_>, routed: &mut Routed) {
        if std::mem::take(&mut self.over_canvas) {
            self.push(PointerKind::Leave, cx, routed);
        }
    }

    fn press(&mut self, button: MouseButton, cx: &RouteCx<'_>) -> Routed {
        // Nothing in the interface uses the side buttons, so they work over panels and the grid.
        let is_side = matches!(button, MouseButton::Back | MouseButton::Forward);
        let free = is_side && !cx.egui_wants_keys;
        if !free && !self.hits_canvas(cx) {
            self.lent.push(button);
            return Routed::egui();
        }
        let mut routed = Routed::default();
        let may_hold =
            cx.contexts.contains(Contexts::IMAGE) && !cx.contexts.contains(Contexts::TOOL);
        let at = self.at(cx);
        self.gestures
            .press(button, may_hold, &at, &mut routed.pointer);
        routed
    }

    /// A button goes back to who has got the press.
    fn release(&mut self, button: MouseButton, cx: &RouteCx<'_>) -> Routed {
        let before = self.lent.len();
        self.lent.retain(|lent| *lent != button);
        if self.lent.len() < before {
            return Routed::egui();
        }
        let mut routed = Routed::default();
        let at = self.at(cx);
        self.gestures.release(button, &at, &mut routed.pointer);
        routed
    }

    fn wheel(&mut self, delta: MouseScrollDelta, cx: &RouteCx<'_>) -> Routed {
        if !self.hits_canvas(cx) {
            return Routed::egui();
        }
        let mut routed = Routed::default();
        match delta {
            // winit counts to the left as positive, since the content moves to the right then.
            MouseScrollDelta::LineDelta(x, y) => {
                let [x, y] = self.wheel.add([-x, y], cx.now);
                if [x, y] != [0; 2] {
                    self.push(PointerKind::Wheel { x, y }, cx, &mut routed);
                }
            }
            MouseScrollDelta::PixelDelta(delta) => {
                let delta = [delta.x as f32, delta.y as f32];
                if delta != [0.0; 2] {
                    self.push(PointerKind::Scroll { delta }, cx, &mut routed);
                }
            }
        }
        routed
    }

    /// The pointer is over the picture and nothing lies above it.
    fn hits_canvas(&self, cx: &RouteCx<'_>) -> bool {
        let position = self.position;
        !cx.egui_wants_pointer && position.is_some_and(|position| is_on_canvas(position, cx))
    }

    fn at(&self, cx: &RouteCx<'_>) -> At {
        At {
            position: self.position.unwrap_or_default(),
            modifiers: self.modifiers,
            time: cx.now,
            scale: cx.scale,
        }
    }

    fn push(&self, kind: PointerKind, cx: &RouteCx<'_>, routed: &mut Routed) {
        routed.pointer.push(event(&self.at(cx), kind));
    }
}

fn event(at: &At, kind: PointerKind) -> PointerEvent {
    PointerEvent {
        kind,
        position: at.position,
        modifiers: at.modifiers,
        time: at.time,
    }
}

/// Before the first pass of egui the whole window is canvas.
fn is_on_canvas([x, y]: [f32; 2], cx: &RouteCx<'_>) -> bool {
    cx.regions.canvas.is_none_or(|canvas| {
        (canvas.x..canvas.x + canvas.width).contains(&x)
            && (canvas.y..canvas.y + canvas.height).contains(&y)
    })
}

#[cfg(test)]
mod tests;
