use std::ops::RangeInclusive;

use egui::{Align2, Id, Key, Rect, Sense, Ui, pos2, vec2};

use super::line::{Line, select_all};
use super::{Preview, Reply, presses, tooltip_now};
use crate::t;
use crate::text::decimal_mark;
use crate::theme::{TextStyle, Theme, space, surface};

pub(super) const WIDTH: f32 = 88.0;

/// A number that the user types, with its unit inside. Up and Down step. Enter or leaving the
/// field keeps the number, Esc brings back the old one.
#[must_use = "call show"]
pub struct NumberField<'a> {
    name: &'a str,
    value: f64,
    range: RangeInclusive<f64>,
    step: f64,
    unit: &'a str,
    width: f32,
    preview: Preview,
}

/// While the field has the focus.
#[derive(Clone)]
struct Editing {
    text: String,
    before: f64,
}

impl<'a> NumberField<'a> {
    pub fn new(name: &'a str, value: f64, range: RangeInclusive<f64>) -> Self {
        Self {
            name,
            value,
            range,
            step: 1.0,
            unit: "",
            width: WIDTH,
            preview: Preview::Live,
        }
    }

    /// For Up and Down. Its decimals are those that a typed number may have.
    pub fn step(mut self, step: f64) -> Self {
        self.step = step;
        self
    }

    /// Such as `s` or `%`. The user may type it as well.
    pub fn unit(mut self, unit: &'a str) -> Self {
        self.unit = unit;
        self
    }

    /// For numbers or units that need more than the usual 88.
    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    #[doc(hidden)]
    pub fn preview(mut self, preview: Preview) -> Self {
        self.preview = preview;
        self
    }

    /// The value is another number inside the range: after each step, and when the typing ends.
    pub fn show(self, ui: &mut Ui) -> Reply<f64> {
        let height = Theme::of(ui.ctx()).control_height();
        let (rect, outer) = ui.allocate_exact_size(vec2(self.width, height), Sense::hover());
        self.show_in(ui, rect, outer.id.with("number"))
    }

    /// In a place that the caller has allocated.
    pub(super) fn show_in(self, ui: &mut Ui, rect: Rect, id: Id) -> Reply<f64> {
        let (low, high) = (*self.range.start(), *self.range.end());
        let decimals = decimals(self.step);
        let fit = |value: f64| rounded(value, decimals).clamp(low, high);
        let key = id.with("editing");
        let mut editing: Option<Editing> = ui.data(|data| data.get_temp(key));
        let mut value = None;
        let mut stepped = false;
        if let Some(editing) = &mut editing
            && ui.memory(|memory| memory.has_focus(id))
        {
            let by = presses(ui, Key::ArrowUp) as f64 - presses(ui, Key::ArrowDown) as f64;
            if by != 0.0 {
                let from = parse(&editing.text, self.unit).unwrap_or(self.value);
                let to = fit(from + by * self.step);
                editing.text = number_text(to, decimals);
                value = Some(to);
                stepped = true;
            }
        }

        let mut text = match &editing {
            Some(editing) => editing.text.clone(),
            None => number_text(self.value, decimals),
        };
        let fits =
            |text: &str| parse(text, self.unit).is_some_and(|value| (low..=high).contains(&value));
        let wrong = editing.is_some() && !fits(&text) || self.preview == Preview::Error;
        let theme = Theme::of(ui.ctx());
        let color = theme.on(surface(ui));
        let unit = TextStyle::Body.line(self.unit, color.text_muted, rect.width() / 2.0);
        let unit = ui.painter().layout_job(unit);
        let right = if self.unit.is_empty() {
            space::S8
        } else {
            space::S8 + unit.size().x + space::S4
        };
        let line = Line {
            id,
            name: self.name,
            hint: "",
            wrong,
            around: [space::S8, right],
            align: Align2::RIGHT_CENTER,
            escape: false,
            preview: self.preview,
        };
        let response = line.show(ui, rect, &mut text);
        let at = pos2(
            rect.right() - space::S8 - unit.size().x,
            rect.center().y - unit.size().y / 2.0,
        );
        ui.painter().galley(at, unit, color.text_muted);

        if response.changed() {
            // The border and the hint follow the new text in the next pass.
            ui.ctx().request_repaint();
        }
        if response.has_focus() {
            // A press on the field puts the cursor there.
            let pointed = ui.input(|input| input.pointer.any_down());
            if editing.is_none() && !pointed || stepped {
                select_all(ui, id, &text);
            }
            if wrong && self.preview == Preview::Live {
                let end = |value| with_unit(&number_text(value, decimals), self.unit);
                let range = t!("kit-number-range", low = end(low), high = end(high));
                tooltip_now(&response, &range, None);
            }
            let before = editing.map_or(self.value, |editing| editing.before);
            ui.data_mut(|data| data.insert_temp(key, Editing { text, before }));
        } else if let Some(editing) = editing {
            ui.data_mut(|data| data.remove::<Editing>(key));
            value = if ui.input(|input| input.key_pressed(Key::Escape)) {
                Some(editing.before)
            } else {
                parse(&text, self.unit).map(fit)
            };
        }
        let value = value.filter(|value| *value != self.value);
        Reply { response, value }
    }
}

/// How many digits behind the mark a step needs, at most 3.
pub(super) fn decimals(step: f64) -> usize {
    (0..3)
        .find(|digits| {
            let scaled = step * 10_f64.powi(*digits);
            (scaled - scaled.round()).abs() < 1e-6
        })
        .unwrap_or(3) as usize
}

pub(super) fn rounded(value: f64, decimals: usize) -> f64 {
    let scale = 10_f64.powi(decimals as i32);
    (value * scale).round() / scale
}

/// With the decimal mark of the system and without zeros at the end.
pub(super) fn number_text(value: f64, decimals: usize) -> String {
    let text = format!("{value:.decimals$}");
    let text = if decimals > 0 {
        text.trim_end_matches('0').trim_end_matches('.')
    } else {
        &text
    };
    text.replace('.', &decimal_mark())
}

/// `80 ms`, `25%`, `1.5x`
pub(super) fn with_unit(number: &str, unit: &str) -> String {
    match unit {
        "" | "%" | "x" => format!("{number}{unit}"),
        _ => format!("{number} {unit}"),
    }
}

/// A number with a point or a comma, and perhaps with its unit.
pub(super) fn parse(text: &str, unit: &str) -> Option<f64> {
    let text = text.trim();
    let number = text.strip_suffix(unit).unwrap_or(text).trim_end();
    let plain = |sign: char| sign.is_ascii_digit() || matches!(sign, '.' | ',' | '-' | '+');
    if !number.chars().all(plain) {
        return None;
    }
    number.replace(',', ".").parse().ok()
}

#[cfg(test)]
mod tests {
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable as _;

    use super::*;
    use crate::theme::install_bundled_fonts;

    fn harness() -> Harness<'static, f64> {
        Harness::builder()
            .with_context_setup(|ctx| {
                install_bundled_fonts(ctx);
                Theme::default().apply(ctx);
            })
            .build_ui_state(
                |ui, value: &mut f64| {
                    let field = NumberField::new("Step", *value, 1.0..=60.0).unit("s");
                    *value = field.show(ui).value.unwrap_or(*value);
                },
                5.0,
            )
    }

    fn type_over(harness: &mut Harness<'static, f64>, text: &str) {
        harness.key_press(Key::Tab);
        harness.run();
        harness.get_by_label("Step").type_text(text);
        harness.run();
    }

    #[test]
    fn numbers_are_read_as_they_are_shown() {
        assert_eq!(number_text(1.5, 2), "1.5");
        assert_eq!(number_text(100.0, 0), "100");
        assert_eq!(number_text(100.0, 1), "100");
        assert_eq!(with_unit("80", "ms"), "80 ms");
        assert_eq!(with_unit("25", "%"), "25%");
        assert_eq!(parse("80 ms", "ms"), Some(80.0));
        assert_eq!(parse(" 1,25x ", "x"), Some(1.25));
        assert_eq!(parse("", "s"), None);
        assert_eq!(parse("inf", ""), None);
        assert_eq!(parse("5 min", "s"), None);
        assert_eq!([1.0, 0.25, 0.5, 5.0].map(decimals), [0, 2, 1, 0]);
    }

    #[test]
    fn enter_keeps_what_was_typed() {
        let mut harness = harness();
        type_over(&mut harness, "12");
        assert_eq!(*harness.state(), 5.0);
        harness.key_press(Key::Enter);
        harness.run();
        assert_eq!(*harness.state(), 12.0);
    }

    #[test]
    fn esc_brings_back_the_old_number() {
        let mut harness = harness();
        type_over(&mut harness, "12");
        harness.key_press(Key::ArrowUp);
        harness.run();
        assert_eq!(*harness.state(), 13.0);
        harness.key_press(Key::Escape);
        harness.run();
        assert_eq!(*harness.state(), 5.0);
    }

    #[test]
    fn a_number_outside_the_range_says_so_and_becomes_its_end() {
        let mut harness = harness();
        type_over(&mut harness, "500");
        assert!(harness.query_by_label("1 s to 60 s").is_some());
        harness.key_press(Key::Tab);
        harness.run();
        assert_eq!(*harness.state(), 60.0);
    }

    #[test]
    fn a_word_changes_nothing() {
        let mut harness = harness();
        type_over(&mut harness, "abc");
        harness.key_press(Key::Enter);
        harness.run();
        assert_eq!(*harness.state(), 5.0);
        assert_eq!(harness.get_by_label("Step").value().as_deref(), Some("5"));
    }
}
