//! Keys and mouse gestures as `keys.toml` writes them: `Ctrl+Shift+K`, `Digit1`, `Mouse4`.

use std::fmt;
use std::str::FromStr;

use winit::event::MouseButton;
use winit::keyboard::{Key, KeyCode, ModifiersState, NamedKey, PhysicalKey};

bitflags::bitflags! {
    /// `CTRL` is the key for commands, which is Command on macOS. `META` is Control there, and the
    /// Windows key elsewhere.
    #[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
    pub struct Mods: u8 {
        const CTRL = 1;
        const ALT = 2;
        const SHIFT = 4;
        const META = 8;
    }
}

const MODS: [(&str, Mods); 4] = [
    ("Ctrl", Mods::CTRL),
    ("Alt", Mods::ALT),
    ("Shift", Mods::SHIFT),
    ("Meta", Mods::META),
];

/// What a binding waits for.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Trigger {
    /// What the key types, in lower case. A sign that needs Shift on the user's keyboard, such as
    /// `?`, stands without it.
    Typed(char),
    Named(NamedKey),
    /// The place of the key, whatever it types.
    Place(KeyCode),
    /// 1 left, 2 right, 3 middle, 4 back, 5 forward.
    Mouse(u8),
    /// Of the left button.
    DoubleClick,
    Hold,
    WheelUp,
    WheelDown,
    WheelLeft,
    WheelRight,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct Chord {
    pub mods: Mods,
    pub trigger: Trigger,
}

/// The text of a binding is no key.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("there is no such key")]
pub struct UnknownKey;

macro_rules! table {
    ($name:ident: $type:ty = $kind:ident { $($value:ident),+ $(,)? }) => {
        const $name: &[(&str, $type)] = &[$((stringify!($value), $kind::$value)),+];
    };
}

// The digit rows and the letters, which is all that a layout moves around.
table!(PLACES: KeyCode = KeyCode {
    KeyA, KeyB, KeyC, KeyD, KeyE, KeyF, KeyG, KeyH, KeyI, KeyJ, KeyK, KeyL, KeyM, KeyN, KeyO, KeyP,
    KeyQ, KeyR, KeyS, KeyT, KeyU, KeyV, KeyW, KeyX, KeyY, KeyZ, Digit0, Digit1, Digit2, Digit3,
    Digit4, Digit5, Digit6, Digit7, Digit8, Digit9, Numpad0, Numpad1, Numpad2, Numpad3, Numpad4,
    Numpad5, Numpad6, Numpad7, Numpad8, Numpad9,
});
table!(NAMED: NamedKey = NamedKey {
    Enter, Tab, Space, Home, End, PageDown, PageUp, Backspace, Delete, Insert, Pause, PrintScreen,
    F1, F2, F3, F4, F5, F6, F7, F8, F9, F10, F11, F12, F13, F14, F15, F16, F17, F18, F19, F20, F21,
    F22, F23, F24, MediaPlayPause, MediaPlay, MediaPause, MediaStop, MediaTrackNext,
    MediaTrackPrevious, BrowserBack, BrowserForward,
});
/// Shorter than the names of winit, and as people say them.
const SHORT: &[(&str, NamedKey)] = &[
    ("Right", NamedKey::ArrowRight),
    ("Left", NamedKey::ArrowLeft),
    ("Up", NamedKey::ArrowUp),
    ("Down", NamedKey::ArrowDown),
    ("Esc", NamedKey::Escape),
    ("Menu", NamedKey::ContextMenu),
];
/// Signs that are hard to read in a list, or that separate the parts.
const SIGNS: &[(&str, char)] = &[
    ("Plus", '+'),
    ("Minus", '-'),
    ("Comma", ','),
    ("Period", '.'),
];
const POINTER: &[(&str, Trigger)] = &[
    ("Mouse1", Trigger::Mouse(1)),
    ("Mouse2", Trigger::Mouse(2)),
    ("Mouse3", Trigger::Mouse(3)),
    ("Mouse4", Trigger::Mouse(4)),
    ("Mouse5", Trigger::Mouse(5)),
    ("DoubleClick", Trigger::DoubleClick),
    ("Hold", Trigger::Hold),
    ("WheelUp", Trigger::WheelUp),
    ("WheelDown", Trigger::WheelDown),
    ("WheelLeft", Trigger::WheelLeft),
    ("WheelRight", Trigger::WheelRight),
];

impl Mods {
    pub fn new(state: ModifiersState) -> Self {
        Self::on(state, cfg!(target_os = "macos"))
    }

    fn on(state: ModifiersState, mac: bool) -> Self {
        let (ctrl, meta) = if mac {
            (state.super_key(), state.control_key())
        } else {
            (state.control_key(), state.super_key())
        };
        let mut mods = Self::empty();
        mods.set(Self::CTRL, ctrl);
        mods.set(Self::ALT, state.alt_key());
        mods.set(Self::SHIFT, state.shift_key());
        mods.set(Self::META, meta);
        mods
    }
}

impl Chord {
    pub const fn new(mods: Mods, trigger: Trigger) -> Self {
        Self { mods, trigger }
    }

    /// The bindings that a pressed key can mean, the best one first.
    pub fn of_key(logical: &Key, place: PhysicalKey, mods: Mods) -> Vec<Self> {
        let mut chords = Vec::with_capacity(4);
        let mut add = |mods, trigger| {
            let chord = Self { mods, trigger };
            if !chords.contains(&chord) {
                chords.push(chord);
            }
        };
        let typed = match logical {
            Key::Character(text) => one_char(text),
            Key::Dead(sign) => *sign,
            Key::Named(name) => {
                add(mods, Trigger::Named(*name));
                None
            }
            Key::Unidentified(_) => None,
        };
        if typed == Some(' ') {
            add(mods, Trigger::Named(NamedKey::Space));
        } else if let Some(sign) = typed {
            let sign = lower(sign);
            if !sign.is_alphabetic() {
                // Shift or AltGr was needed to type it. AltGr is Ctrl and Alt on Windows.
                add(mods - Mods::SHIFT, Trigger::Typed(sign));
                if mods.contains(Mods::CTRL | Mods::ALT) {
                    let left = mods - Mods::CTRL - Mods::ALT - Mods::SHIFT;
                    add(left, Trigger::Typed(sign));
                }
            }
            add(mods, Trigger::Typed(sign));
        }
        if let PhysicalKey::Code(code) = place {
            add(mods, Trigger::Place(code));
            // On a Greek or Russian keyboard no key types a Latin letter.
            if let Some(sign) = typed
                && !sign.is_ascii()
                && let Some(latin) = latin(code)
                && latin.is_ascii_alphabetic()
            {
                add(mods, Trigger::Typed(latin));
            }
        }
        chords
    }

    /// Whether one press can mean both, on the usual Latin keyboard.
    pub fn overlaps(self, other: Self) -> bool {
        let typed = |trigger| match trigger {
            Trigger::Place(code) => latin(code).map(Trigger::Typed),
            trigger => Some(trigger),
        };
        // Digit1 and Numpad1 are two keys.
        let places = matches!(
            (self.trigger, other.trigger),
            (Trigger::Place(_), Trigger::Place(_))
        );
        self == other
            || !places && self.mods == other.mods && typed(self.trigger) == typed(other.trigger)
    }
}

/// A press for the field that waits for a key.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Heard {
    /// All that it can mean, the best first.
    pub chords: Vec<Chord>,
    /// The one to store: letters and signs by what they type, digits by their place.
    pub best: Chord,
    /// A letter by its place.
    pub place: Option<Chord>,
}

impl Heard {
    pub fn new(logical: &Key, place: PhysicalKey, mods: Mods) -> Option<Self> {
        if let Key::Named(
            NamedKey::Shift
            | NamedKey::Control
            | NamedKey::Alt
            | NamedKey::AltGraph
            | NamedKey::Super
            | NamedKey::Meta
            | NamedKey::Hyper
            | NamedKey::Fn
            | NamedKey::CapsLock
            | NamedKey::NumLock,
        ) = logical
        {
            return None;
        }
        // The rest has no name in `keys.toml`.
        let is_known = |chord: &Chord| chord.to_string().parse() == Ok(*chord);
        let mut chords = Chord::of_key(logical, place, mods);
        chords.retain(is_known);
        let mut places = chords.iter().copied();
        let place = places.find(|chord| matches!(chord.trigger, Trigger::Place(_)));
        let is_letter = |chord: &Chord| match chord.trigger {
            Trigger::Place(code) => latin(code).is_some_and(|sign| sign.is_ascii_alphabetic()),
            _ => false,
        };
        let digit = place.filter(|chord| !is_letter(chord) && matches!(logical, Key::Character(_)));
        let best = digit.or_else(|| chords.first().copied())?;
        Some(Self {
            place: place.filter(|chord| is_letter(chord) && *chord != best),
            best,
            chords,
        })
    }

    /// A mouse button in place of a key.
    pub fn button(button: MouseButton, mods: Mods) -> Option<Self> {
        let best = Chord::new(mods, Trigger::button(button)?);
        Some(Self {
            chords: vec![best],
            best,
            place: None,
        })
    }
}

impl Trigger {
    pub const ESC: Self = Self::Named(NamedKey::Escape);

    pub fn is_wheel(self) -> bool {
        matches!(
            self,
            Self::WheelUp | Self::WheelDown | Self::WheelLeft | Self::WheelRight
        )
    }

    pub fn button(button: MouseButton) -> Option<Self> {
        Some(Self::Mouse(match button {
            MouseButton::Left => 1,
            MouseButton::Right => 2,
            MouseButton::Middle => 3,
            MouseButton::Back => 4,
            MouseButton::Forward => 5,
            MouseButton::Other(_) => return None,
        }))
    }

    fn parse(name: &str) -> Option<Self> {
        fn find<T: Copy>(table: &[(&str, T)], name: &str) -> Option<T> {
            let mut names = table.iter();
            names
                .find(|(known, _)| known.eq_ignore_ascii_case(name))
                .map(|(_, value)| *value)
        }
        if let Some(sign) = one_char(name) {
            return (!sign.is_whitespace() && !sign.is_control()).then(|| Self::Typed(lower(sign)));
        }
        find(NAMED, name)
            .or_else(|| find(SHORT, name))
            .map(Self::Named)
            .or_else(|| find(SIGNS, name).map(Self::Typed))
            .or_else(|| find(PLACES, name).map(Self::Place))
            .or_else(|| find(POINTER, name))
    }
}

impl FromStr for Chord {
    type Err = UnknownKey;

    /// Upper and lower case mean the same.
    fn from_str(text: &str) -> Result<Self, UnknownKey> {
        let mut mods = Mods::empty();
        let mut rest = text.trim();
        // A plus at the end is the key itself.
        while let Some((name, after)) = rest.split_once('+').filter(|(name, _)| !name.is_empty()) {
            let known = MODS
                .iter()
                .find(|(known, _)| known.eq_ignore_ascii_case(name.trim()));
            mods |= known.ok_or(UnknownKey)?.1;
            rest = after.trim();
        }
        let trigger = Trigger::parse(rest).ok_or(UnknownKey)?;
        Ok(Self { mods, trigger })
    }
}

/// The form for `keys.toml`, tooltips and menus.
impl fmt::Display for Chord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (name, flag) in MODS {
            if self.mods.contains(flag) {
                write!(f, "{name}+")?;
            }
        }
        fn name<T: PartialEq>(table: &[(&'static str, T)], value: &T) -> Option<&'static str> {
            let mut names = table.iter();
            names
                .find(|(_, known)| known == value)
                .map(|(name, _)| *name)
        }
        let known = match &self.trigger {
            Trigger::Typed(sign) => match name(SIGNS, sign) {
                Some(name) => Some(name),
                None => return write!(f, "{}", upper(*sign)),
            },
            Trigger::Named(key) => name(SHORT, key).or_else(|| name(NAMED, key)),
            Trigger::Place(code) => name(PLACES, code),
            trigger => name(POINTER, trigger),
        };
        match known {
            Some(name) => f.write_str(name),
            // Only from a key that no table has, which no binding can name.
            None => write!(f, "{:?}", self.trigger),
        }
    }
}

fn one_char(text: &str) -> Option<char> {
    only(text.chars())
}

fn lower(sign: char) -> char {
    only(sign.to_lowercase()).unwrap_or(sign)
}

fn upper(sign: char) -> char {
    only(sign.to_uppercase()).unwrap_or(sign)
}

/// Some letters become two in the other case.
fn only(mut chars: impl Iterator<Item = char>) -> Option<char> {
    chars.next().filter(|_| chars.next().is_none())
}

/// What the key at this place types on a US keyboard, for the places that bindings can name.
fn latin(code: KeyCode) -> Option<char> {
    let (name, _) = PLACES.iter().find(|(_, known)| *known == code)?;
    name.chars().last().map(|sign| sign.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chord(text: &str) -> Chord {
        text.parse().unwrap()
    }

    fn typed(text: &str, code: KeyCode, mods: Mods) -> Vec<String> {
        let chords = Chord::of_key(&Key::Character(text.into()), PhysicalKey::Code(code), mods);
        chords.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn a_press_is_heard_as_it_is_stored() {
        let hear = |key: Key, code, mods| {
            let heard = Heard::new(&key, PhysicalKey::Code(code), mods)?;
            Some((
                heard.best.to_string(),
                heard.place.map(|place| place.to_string()),
            ))
        };
        let sign = |sign: &str| Key::Character(sign.into());
        let some = |best: &str, place: Option<&str>| Some((best.into(), place.map(Into::into)));
        let none = Mods::empty();
        assert_eq!(
            hear(sign("l"), KeyCode::KeyL, Mods::CTRL),
            some("Ctrl+L", Some("Ctrl+KeyL"))
        );
        assert_eq!(hear(sign("&"), KeyCode::Digit1, none), some("Digit1", None));
        assert_eq!(
            hear(sign("5"), KeyCode::Numpad5, none),
            some("Numpad5", None)
        );
        let home = Key::Named(NamedKey::Home);
        assert_eq!(hear(home, KeyCode::Numpad7, none), some("Home", None));
        let play = Key::Named(NamedKey::MediaPlayPause);
        assert_eq!(
            hear(play, KeyCode::MediaPlayPause, none),
            some("MediaPlayPause", None)
        );
        assert_eq!(
            hear(sign("k"), KeyCode::KeyK, Mods::META),
            some("Meta+K", Some("Meta+KeyK"))
        );
        let shift = Key::Named(NamedKey::Shift);
        assert_eq!(hear(shift, KeyCode::ShiftLeft, Mods::SHIFT), None);
    }

    #[test]
    fn names_survive_a_round_trip() {
        for text in [
            "Ctrl+Alt+Shift+K",
            "Plus",
            "Ctrl+Minus",
            "?",
            "Shift+F6",
            "Digit1",
            "Ctrl+KeyL",
            "Ctrl+'",
            "Alt+Left",
            "Esc",
            "Ctrl+WheelUp",
            "Mouse4",
            "DoubleClick",
            "Meta+Space",
        ] {
            assert_eq!(chord(text).to_string(), text);
        }
        assert_eq!(chord("shift + ctrl + k"), chord("Ctrl+Shift+K"));
        assert_eq!(chord("Ctrl++"), chord("Ctrl+Plus"));
        assert_eq!(chord("+"), chord("Plus"));
        for text in ["", "Ctrl+", "Hyper+K", "Ctrl+K+L", "Ctrl K", "Mouse9"] {
            assert_eq!(text.parse::<Chord>(), Err(UnknownKey), "{text}");
        }
    }

    #[test]
    fn letters_need_shift_and_signs_do_not() {
        let shift = Mods::SHIFT;
        assert_eq!(typed("T", KeyCode::KeyT, shift), ["Shift+T", "Shift+KeyT"]);
        // Caps Lock.
        assert_eq!(typed("T", KeyCode::KeyT, Mods::empty()), ["T", "KeyT"]);
        assert_eq!(
            typed("?", KeyCode::Slash, shift)[..2],
            ["?".to_owned(), "Shift+?".to_owned()]
        );
        // Ctrl+Plus on a US keyboard.
        assert_eq!(
            typed("+", KeyCode::Equal, Mods::CTRL | shift)[0],
            "Ctrl+Plus"
        );
    }

    #[test]
    fn digits_work_by_place_on_a_french_keyboard() {
        let chords = typed("&", KeyCode::Digit1, Mods::empty());
        assert_eq!(chords, ["&", "Digit1"]);
    }

    #[test]
    fn alt_gr_types_a_sign() {
        let chords = typed("\\", KeyCode::Minus, Mods::CTRL | Mods::ALT);
        assert_eq!(chords[..2], ["Ctrl+Alt+\\".to_owned(), "\\".to_owned()]);
    }

    #[test]
    fn a_russian_keyboard_reaches_latin_letters() {
        let chords = typed("с", KeyCode::KeyC, Mods::CTRL);
        assert_eq!(chords.last().map(String::as_str), Some("Ctrl+C"));
    }

    #[test]
    fn command_is_ctrl_on_macos() {
        let state = ModifiersState::SUPER | ModifiersState::SHIFT;
        assert_eq!(Mods::on(state, true), Mods::CTRL | Mods::SHIFT);
        assert_eq!(Mods::on(state, false), Mods::META | Mods::SHIFT);
        assert_eq!(Mods::on(ModifiersState::CONTROL, true), Mods::META);
    }

    #[test]
    fn a_place_and_its_letter_overlap() {
        assert!(chord("L").overlaps(chord("KeyL")));
        assert!(chord("Ctrl+Digit1").overlaps(chord("Ctrl+1")));
        assert!(!chord("Digit1").overlaps(chord("Numpad1")));
        assert!(!chord("L").overlaps(chord("Shift+KeyL")));
        assert!(!chord("Up").overlaps(chord("WheelUp")));
    }
}
