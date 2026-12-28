use egui::{
    Event, EventFilter, InputState, Key, Modifiers, PointerButton, Response, Role, Sense, Stroke,
    StrokeKind, Ui, WidgetInfo, vec2,
};

use super::{Preview, Reply, accent, focus_ring, shows_focus, state};
use crate::t;
use crate::theme::{ControlKind, ControlState, TextStyle, Theme, radius, space, surface};

/// Takes the next key, mouse button or turn of the wheel as a binding and shows it as `keys.toml`
/// writes it: `Ctrl+Shift+K`, `Digit1`, `Mouse4`.
///
/// While it listens every key belongs to it, Tab and Enter too, and Esc gives up. One press ends
/// the listening, so that the keyboard can leave the box. A click, Enter or Space starts it again.
#[must_use = "call show"]
pub struct KeyCapture<'a> {
    name: &'a str,
    binding: &'a str,
    heard: Option<&'a str>,
    start: bool,
    wrong: bool,
    preview: Preview,
}

/// What a [`KeyCapture`] has got.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Captured {
    Binding {
        text: String,
        /// The same press by the place of its key, `Ctrl+KeyL` for `Ctrl+L`. Only for letters.
        place: Option<String>,
    },
    /// Esc while it listened.
    Cancel,
}

const HEIGHT: f32 = 48.0;

impl<'a> KeyCapture<'a> {
    /// `binding` is the last one that was captured, or empty.
    pub fn new(name: &'a str, binding: &'a str) -> Self {
        Self {
            name,
            binding,
            heard: None,
            start: false,
            wrong: false,
            preview: Preview::Live,
        }
    }

    /// Takes the focus and listens from this pass on. For the first pass of a dialog.
    pub fn start(mut self, start: bool) -> Self {
        self.start = start;
        self
    }

    /// Whether every key goes to the box with this id.
    pub fn listens(ctx: &egui::Context, id: egui::Id) -> bool {
        let listens = ctx.data(|data| data.get_temp(id.with("listens")));
        listens.unwrap_or(false)
    }

    /// A binding that the owner of the window made from its own events. It wins over what egui
    /// tells, which knows no media keys apart, no numeric pad and no Windows key.
    pub fn heard(mut self, heard: Option<&'a str>) -> Self {
        self.heard = heard;
        self
    }

    /// The binding cannot be used. The text below says why.
    pub fn wrong(mut self, wrong: bool) -> Self {
        self.wrong = wrong;
        self
    }

    /// Focus shows it listening, pressed shows it with modifiers held.
    #[doc(hidden)]
    pub fn preview(mut self, preview: Preview) -> Self {
        self.preview = preview;
        self
    }

    /// As wide as the space there is.
    pub fn show(self, ui: &mut Ui) -> Reply<Captured> {
        let theme = Theme::of(ui.ctx());
        let color = theme.on(surface(ui));
        let size = vec2(ui.available_width(), HEIGHT);
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        let key = response.id.with("listens");
        let mut listens: bool = ui.data(|data| data.get_temp(key)).unwrap_or(false);
        let mut value = None;
        if self.start {
            response.request_focus();
            listens = true;
        } else if listens && !ui.memory(|memory| memory.has_focus(response.id)) {
            // Not that of the window: it still listens when the user comes back to it.
            listens = false;
        } else if listens {
            value = self.listen(ui, &response);
            listens = value.is_none();
        } else if response.double_clicked() {
            // Its first click has started the listening, or was a binding with a modifier.
            let mods = ui.input(|input| input.modifiers);
            value = Some(binding(mods, "DoubleClick"));
        } else if response.clicked() {
            response.request_focus();
            listens = true;
        }
        if listens {
            ui.memory_mut(|memory| {
                let all = EventFilter {
                    tab: true,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                };
                memory.set_focus_lock_filter(response.id, all);
            });
        } else if value.is_some() {
            ui.memory_mut(|memory| {
                memory.set_focus_lock_filter(response.id, EventFilter::default());
            });
        }
        let before = ui.data_mut(|data| {
            let before: Option<bool> = data.get_temp(key);
            data.insert_temp(key, listens);
            before
        });
        if before.unwrap_or(false) != listens {
            // egui gives the keys to a control that has had the focus for one pass.
            ui.ctx().request_repaint();
        }

        let shows_listening = listens || matches!(self.preview, Preview::Focus | Preview::Pressed);
        let held = match self.preview {
            Preview::Pressed => "Ctrl+Shift+".to_owned(),
            _ => modifiers_text(ui.input(|input| input.modifiers)),
        };
        let fresh = match &value {
            Some(Captured::Binding { text, .. }) => Some(text.as_str()),
            _ => None,
        };
        let empty = t!("kit-capture-empty");
        let press = t!("kit-capture-press");
        let (text, ink) = if let Some(fresh) = fresh {
            (fresh, color.text)
        } else if shows_listening && !held.is_empty() {
            (held.as_str(), color.text_secondary)
        } else if shows_listening {
            (press.as_str(), color.text_muted)
        } else if self.binding.is_empty() {
            (empty.as_str(), color.text_muted)
        } else {
            (self.binding, color.text)
        };
        let over = match state(&response, self.preview) {
            ControlState::Hover if !shows_listening => ControlState::Hover,
            _ => ControlState::Rest,
        };
        let look = theme.control(surface(ui), ControlKind::Plain, over);
        let fill = if over == ControlState::Rest {
            color.window
        } else {
            look.fill
        };
        let border = if self.wrong {
            Stroke::new(theme.line_width(), color.danger)
        } else {
            look.border
        };
        let painter = ui.painter();
        painter.rect(rect, radius::CONTROL, fill, border, StrokeKind::Inside);
        let style = if text == empty || text == press {
            TextStyle::Body
        } else {
            TextStyle::State
        };
        let galley = painter.layout_job(style.line(text, ink, rect.width() - 2.0 * space::S12));
        painter.galley(rect.center() - galley.size() / 2.0, galley, ink);
        // Every key goes here while it listens, so the ring shows after a click as well.
        if shows_listening || shows_focus(&response, self.preview) {
            focus_ring(ui, rect, accent(ui));
        }
        response.widget_info(|| {
            let mut info = WidgetInfo::labeled(Role::Button, ui.is_enabled(), self.name);
            info.current_text_value = Some(text.to_owned());
            info
        });
        if listens {
            // A screen reader says what to do, and then the binding.
            ui.ctx().accesskit_node_builder(response.id, |node| {
                node.set_live(egui::accesskit::Live::Polite);
            });
        }
        Reply { response, value }
    }

    /// The first thing among the events of this pass that can be a binding.
    fn listen(&self, ui: &Ui, response: &Response) -> Option<Captured> {
        if let Some(heard) = self.heard {
            ui.input_mut(take_keys);
            return Some(match heard {
                "Esc" => Captured::Cancel,
                _ => Captured::Binding {
                    text: heard.to_owned(),
                    place: None,
                },
            });
        }
        let inside = response.contains_pointer();
        if inside && response.double_clicked() {
            let mods = ui.input(|input| input.modifiers);
            return Some(binding(mods, "DoubleClick"));
        }
        let found = ui.input(|input| {
            let mut events = input.events.iter();
            events.find_map(|event| of_event(event, input.modifiers, inside))
        });
        // Nobody else may act on a key while this waits for one.
        ui.input_mut(take_keys);
        found
    }
}

fn take_keys(input: &mut InputState) {
    input.events.retain(|event| {
        !matches!(
            event,
            Event::Key { .. } | Event::Text(_) | Event::Copy | Event::Cut | Event::Paste(_)
        )
    });
}

fn binding(mods: Modifiers, trigger: &str) -> Captured {
    Captured::Binding {
        text: format!("{}{trigger}", modifiers_text(mods)),
        place: None,
    }
}

/// In the order of `keys.toml`. `Ctrl` is the key for commands, which is Command on macOS.
fn modifiers_text(mods: Modifiers) -> String {
    let mut text = String::new();
    for (name, held) in [
        ("Ctrl+", mods.command),
        ("Alt+", mods.alt),
        ("Shift+", mods.shift),
        ("Meta+", cfg!(target_os = "macos") && mods.ctrl),
    ] {
        if held {
            text.push_str(name);
        }
    }
    text
}

fn of_event(event: &Event, now: Modifiers, inside: bool) -> Option<Captured> {
    let command = Modifiers::COMMAND;
    match event {
        Event::Key {
            key: Key::Escape,
            pressed: true,
            modifiers,
            ..
        } if !modifiers.any() => Some(Captured::Cancel),
        Event::Key {
            key,
            physical_key,
            pressed: true,
            repeat: false,
            modifiers,
        } => of_key(*key, *physical_key, *modifiers),
        // The window layer turns these three into orders.
        Event::Copy => of_key(Key::C, Some(Key::C), command),
        Event::Cut => of_key(Key::X, Some(Key::X), command),
        Event::Paste(_) => of_key(Key::V, Some(Key::V), command),
        Event::PointerButton {
            button,
            pressed: true,
            modifiers,
            ..
        } if inside => {
            let name = match button {
                // Without a modifier it only gives the box the focus.
                PointerButton::Primary if !modifiers.any() => return None,
                PointerButton::Primary => "Mouse1",
                PointerButton::Secondary => "Mouse2",
                PointerButton::Middle => "Mouse3",
                PointerButton::Extra1 => "Mouse4",
                PointerButton::Extra2 => "Mouse5",
            };
            Some(binding(*modifiers, name))
        }
        Event::MouseWheel { delta, .. } if inside => {
            // Positive means that the content moves down or to the right.
            let name = if delta.y > 0.0 {
                "WheelUp"
            } else if delta.y < 0.0 {
                "WheelDown"
            } else if delta.x > 0.0 {
                "WheelLeft"
            } else if delta.x < 0.0 {
                "WheelRight"
            } else {
                return None;
            };
            Some(binding(now, name))
        }
        _ => None,
    }
}

/// Letters and signs by what they type, digits by their place, as the usual keys do it.
fn of_key(key: Key, place: Option<Key>, mods: Modifiers) -> Option<Captured> {
    let digit = |key| DIGITS.iter().position(|known| *known == key);
    let is_letter = |key: Key| (Key::A..=Key::Z).contains(&key);
    if is_letter(key) {
        let place = place.filter(|place| is_letter(*place));
        let mods = modifiers_text(mods);
        return Some(Captured::Binding {
            text: format!("{mods}{}", key.name()),
            place: place.map(|place| format!("{mods}Key{}", place.name())),
        });
    }
    if let Some(sign) = sign(key) {
        // Shift only helped to type it.
        let mods = Modifiers {
            shift: false,
            ..mods
        };
        return Some(binding(mods, sign));
    }
    if let Some(digit) = place.and_then(digit).or_else(|| digit(key)) {
        return Some(binding(mods, &format!("Digit{digit}")));
    }
    named(key).map(|name| binding(mods, name))
}

const DIGITS: [Key; 10] = [
    Key::Num0,
    Key::Num1,
    Key::Num2,
    Key::Num3,
    Key::Num4,
    Key::Num5,
    Key::Num6,
    Key::Num7,
    Key::Num8,
    Key::Num9,
];

fn sign(key: Key) -> Option<&'static str> {
    Some(match key {
        Key::Plus => "Plus",
        Key::Minus => "Minus",
        Key::Comma => "Comma",
        Key::Period => "Period",
        Key::Colon => ":",
        Key::Semicolon => ";",
        Key::Backslash => "\\",
        Key::Slash => "/",
        Key::Pipe => "|",
        Key::Questionmark => "?",
        Key::Exclamationmark => "!",
        Key::OpenBracket => "[",
        Key::CloseBracket => "]",
        Key::OpenCurlyBracket => "{",
        Key::CloseCurlyBracket => "}",
        Key::Backtick => "`",
        Key::Equals => "=",
        Key::Quote => "'",
        _ => return None,
    })
}

/// The names that `keys.toml` knows. The rest cannot be bound.
fn named(key: Key) -> Option<&'static str> {
    Some(match key {
        Key::ArrowDown => "Down",
        Key::ArrowLeft => "Left",
        Key::ArrowRight => "Right",
        Key::ArrowUp => "Up",
        Key::Escape => "Esc",
        Key::Tab => "Tab",
        Key::Backspace => "Backspace",
        Key::Enter => "Enter",
        Key::Space => "Space",
        Key::Insert => "Insert",
        Key::Delete => "Delete",
        Key::Home => "Home",
        Key::End => "End",
        Key::PageUp => "PageUp",
        Key::PageDown => "PageDown",
        Key::PrintScreen => "PrintScreen",
        Key::Pause => "Pause",
        Key::Menu => "Menu",
        Key::BrowserBack => "BrowserBack",
        Key::BrowserForward => "BrowserForward",
        Key::MediaPlayPause => "MediaPlayPause",
        Key::MediaStop => "MediaStop",
        Key::MediaTrackNext => "MediaTrackNext",
        Key::MediaTrackPrevious => "MediaTrackPrevious",
        _ if (Key::F1..=Key::F24).contains(&key) => key.name(),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable as _;

    use super::*;
    use crate::theme::install_bundled_fonts;
    use crate::widgets::Button;

    #[derive(Default)]
    struct State {
        started: bool,
        got: Vec<Captured>,
        other: u32,
    }

    fn harness() -> Harness<'static, State> {
        let mut harness = Harness::builder()
            .with_context_setup(|ctx| {
                install_bundled_fonts(ctx);
                Theme::default().apply(ctx);
            })
            .build_ui_state(
                |ui, state: &mut State| {
                    let binding = match state.got.last() {
                        Some(Captured::Binding { text, .. }) => text.clone(),
                        _ => String::new(),
                    };
                    let start = !std::mem::replace(&mut state.started, true);
                    let capture = KeyCapture::new("New key", &binding).start(start);
                    state.got.extend(capture.show(ui).value);
                    state.other += u32::from(ui.add(Button::new("Set key")).clicked());
                },
                State::default(),
            );
        harness.run();
        harness
    }

    fn last(harness: &Harness<'static, State>) -> String {
        match harness.state().got.last() {
            Some(Captured::Binding { text, .. }) => text.clone(),
            other => format!("{other:?}"),
        }
    }

    #[test]
    fn it_takes_keys_that_mean_something_elsewhere() {
        for (mods, key, wanted) in [
            (Modifiers::NONE, Key::Tab, "Tab"),
            (Modifiers::NONE, Key::Enter, "Enter"),
            (Modifiers::NONE, Key::F12, "F12"),
            (Modifiers::NONE, Key::ArrowRight, "Right"),
            (Modifiers::COMMAND, Key::PageDown, "Ctrl+PageDown"),
            (Modifiers::SHIFT, Key::Questionmark, "?"),
            (Modifiers::NONE, Key::Num1, "Digit1"),
        ] {
            let mut harness = harness();
            harness.key_press_modifiers(mods, key);
            harness.run();
            assert_eq!(last(&harness), wanted);
            assert_eq!(
                harness.get_by_label("New key").value().as_deref(),
                Some(wanted)
            );
            assert_eq!(harness.state().got.len(), 1);
            assert_eq!(harness.state().other, 0);
        }
    }

    #[test]
    fn the_keyboard_can_leave_after_one_press() {
        let mut harness = harness();
        harness.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::K);
        harness.run();
        let wanted = Captured::Binding {
            text: "Ctrl+Shift+K".to_owned(),
            place: None,
        };
        assert_eq!(harness.state().got, [wanted]);
        harness.key_press(Key::Tab);
        harness.run();
        assert!(harness.get_by_label("Set key").is_focused());
        harness.key_press(Key::Enter);
        harness.run();
        assert_eq!(harness.state().other, 1);
        assert_eq!(harness.state().got.len(), 1);
    }

    #[test]
    fn enter_listens_again_and_esc_gives_up() {
        let mut harness = harness();
        harness.key_press(Key::A);
        harness.run();
        harness.key_press(Key::Enter);
        harness.run();
        assert_eq!(last(&harness), "A");
        assert_eq!(
            harness.get_by_label("New key").value().as_deref(),
            Some("Press a key")
        );
        harness.key_press(Key::Escape);
        harness.run();
        assert_eq!(harness.state().got.last(), Some(&Captured::Cancel));
    }

    #[test]
    fn the_mouse_counts_inside_the_box() {
        let mut harness = harness();
        let capture = harness.get_by_label("New key");
        capture.click_button(PointerButton::Extra1);
        harness.run();
        assert_eq!(last(&harness), "Mouse4");
        harness.get_by_label("New key").click();
        harness.run();
        harness.event(Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            source: egui::MouseWheelSource::Wheel,
            delta: vec2(0.0, 1.0),
            phase: egui::TouchPhase::Move,
            modifiers: Modifiers::NONE,
        });
        harness.run();
        assert_eq!(last(&harness), "WheelUp");
        assert_eq!(harness.state().got.len(), 2);
    }

    #[test]
    fn letters_have_a_place_and_digits_are_one() {
        let shift = Modifiers::SHIFT;
        // A French keyboard types A where Q is.
        assert_eq!(
            of_key(Key::A, Some(Key::Q), shift),
            Some(Captured::Binding {
                text: "Shift+A".to_owned(),
                place: Some("Shift+KeyQ".to_owned()),
            })
        );
        assert_eq!(
            of_key(Key::Num1, Some(Key::Num1), shift),
            Some(binding(shift, "Digit1"))
        );
        assert_eq!(of_key(Key::ShiftLeft, None, shift), None);
    }
}
