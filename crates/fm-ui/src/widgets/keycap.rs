use egui::{Key, Rect, Role, Sense, StrokeKind, Ui, WidgetInfo, vec2};

use super::{Preview, Reply, accent, focus_ring, presses, shows_focus, state};
use crate::text;
use crate::theme::{ControlKind, ControlState, TextStyle, Theme, radius, space, surface};

/// One key of a command, as in the list of keys. A click or Enter opens it for change, Delete
/// removes it.
#[must_use = "call show"]
pub struct KeyCap<'a> {
    text: &'a str,
    own: bool,
    wrong: bool,
    preview: Preview,
}

/// What the user wants from a [`KeyCap`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeyCapAction {
    Change,
    Remove,
}

const HEIGHT: f32 = 22.0;
const PADDING: f32 = 6.0;

impl<'a> KeyCap<'a> {
    /// The text is what the user reads, see [`key_name`].
    pub fn new(text: &'a str) -> Self {
        Self {
            text,
            own: false,
            wrong: false,
            preview: Preview::Live,
        }
    }

    /// The user has set it. The others come from the preset and are a little weaker.
    pub fn own(mut self, own: bool) -> Self {
        self.own = own;
        self
    }

    /// Another binding takes the key away. The row says which one.
    pub fn wrong(mut self, wrong: bool) -> Self {
        self.wrong = wrong;
        self
    }

    #[doc(hidden)]
    pub fn preview(mut self, preview: Preview) -> Self {
        self.preview = preview;
        self
    }

    pub fn show(self, ui: &mut Ui) -> Reply<KeyCapAction> {
        let theme = Theme::of(ui.ctx());
        let color = theme.on(surface(ui));
        let style = TextStyle::Figure;
        let room = (ui.available_width() - 2.0 * PADDING).max(0.0);
        let job = style.line(self.text, egui::Color32::PLACEHOLDER, room);
        let galley = ui.painter().layout_job(job);
        let width = (galley.size().x + 2.0 * PADDING).ceil().max(HEIGHT);
        let size = vec2(width, theme.size(space::S24));
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        response.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), self.text));

        let state = state(&response, self.preview);
        let mut look = theme.control(surface(ui), ControlKind::Plain, state);
        if self.wrong {
            look.border.color = color.danger;
        }
        let ink = if self.own || state != ControlState::Rest {
            color.text
        } else {
            color.text_secondary
        };
        let cap = Rect::from_center_size(rect.center(), vec2(width, HEIGHT));
        let painter = ui.painter();
        painter.rect(
            cap,
            radius::CONTROL,
            look.fill,
            look.border,
            StrokeKind::Inside,
        );
        painter.galley(cap.center() - galley.size() / 2.0, galley, ink);
        if shows_focus(&response, self.preview) {
            focus_ring(ui, cap, accent(ui));
        }

        let mut value = response.clicked().then_some(KeyCapAction::Change);
        if response.has_focus() && presses(ui, Key::Delete) + presses(ui, Key::Backspace) > 0 {
            value = Some(KeyCapAction::Remove);
        }
        Reply { response, value }
    }
}

/// A binding of `keys.toml` as people name it: `Ctrl+PageDown` becomes `Ctrl+Page Down`, `Digit1`
/// becomes `1`. On macOS the modifiers are the signs of its menus.
pub fn key_name(binding: &str) -> String {
    name_on(binding, cfg!(target_os = "macos"))
}

fn name_on(binding: &str, mac: bool) -> String {
    let mut name = String::new();
    let mut rest = binding;
    // A plus at the end is the key itself.
    while let Some((part, after)) = rest.split_once('+').filter(|(part, _)| !part.is_empty()) {
        if after.is_empty() {
            break;
        }
        let sign = match part {
            "Ctrl" if mac => Some('\u{2318}'),
            "Alt" if mac => Some('\u{2325}'),
            "Shift" if mac => Some('\u{21E7}'),
            "Meta" if mac => Some('\u{2303}'),
            _ => None,
        };
        match sign {
            Some(sign) => name.push(sign),
            None => {
                name.push_str(&word(part));
                name.push('+');
            }
        }
        rest = after;
    }
    name.push_str(&word(rest));
    name
}

/// One key, or one modifier.
fn word(key: &str) -> String {
    let plain = |rest: &str| rest.chars().count() == 1;
    for start in ["Digit", "Key"] {
        if let Some(rest) = key.strip_prefix(start).filter(|rest| plain(rest)) {
            return rest.to_owned();
        }
    }
    if let Some(digit) = key.strip_prefix("Numpad").filter(|rest| plain(rest)) {
        return crate::t!("kit-key-numpad", digit = digit);
    }
    match key {
        "Plus" => "+".to_owned(),
        "Minus" => "-".to_owned(),
        "Comma" => ",".to_owned(),
        "Period" => ".".to_owned(),
        _ if key.is_ascii() && key.len() > 1 => {
            let id = format!("kit-key-{}", key.to_ascii_lowercase());
            text::lookup(&id, &[]).unwrap_or_else(|| key.to_owned())
        }
        _ => key.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable as _;

    use super::*;
    use crate::theme::install_bundled_fonts;

    #[test]
    fn keys_have_the_names_that_people_use() {
        for (binding, name) in [
            ("Ctrl+Shift+K", "Ctrl+Shift+K"),
            ("Ctrl+Plus", "Ctrl++"),
            ("Digit1", "1"),
            ("Alt+KeyL", "Alt+L"),
            ("Numpad7", "Num 7"),
            ("PageDown", "Page Down"),
            ("Ctrl+WheelUp", "Ctrl+Wheel up"),
            ("Mouse4", "Mouse 4"),
            ("F12", "F12"),
            ("+", "+"),
            ("Ctrl++", "Ctrl++"),
            ("?", "?"),
        ] {
            assert_eq!(name_on(binding, false), name);
        }
        assert_eq!(name_on("Ctrl+Shift+K", true), "\u{2318}\u{21E7}K");
    }

    #[test]
    fn a_cap_opens_and_goes() {
        let mut harness = Harness::builder()
            .with_context_setup(|ctx| {
                install_bundled_fonts(ctx);
                Theme::default().apply(ctx);
            })
            .build_ui_state(
                |ui, got: &mut Vec<KeyCapAction>| {
                    got.extend(KeyCap::new("Page Down").show(ui).value);
                },
                Vec::new(),
            );
        harness.get_by_label("Page Down").click();
        harness.run();
        harness.key_press(Key::Tab);
        harness.run();
        harness.key_press(Key::Enter);
        harness.run();
        harness.key_press(Key::Delete);
        harness.run();
        assert_eq!(
            *harness.state(),
            [
                KeyCapAction::Change,
                KeyCapAction::Change,
                KeyCapAction::Remove
            ]
        );
    }
}
