use std::ops::RangeInclusive;

use egui::accesskit::Action;
use egui::{
    CornerRadius, EventFilter, Key, Rect, Response, Sense, Stroke, StrokeKind, Ui, WidgetInfo,
    pos2, vec2,
};

use super::number::{self, NumberField, decimals, number_text, rounded, with_unit};
use super::{Preview, accent, last_input_was_key, presses, shows_focus, state};
use crate::t;
use crate::theme::{ControlKind, ControlState, RING, TextStyle, Theme, radius, space, surface};

const LINE: f32 = 160.0;
const THICK: f32 = 4.0;
const KNOB: f32 = 7.0;
/// Of a named place.
const MARK: f32 = 2.0;
/// Steps of Page Up and Page Down.
const PAGE: usize = 5;

/// A value on a line, for a form. The value stands at the left. Arrows move one step, Page Up and
/// Page Down five, Home and End go to the ends. The wheel goes to the page around it.
#[must_use = "call show"]
pub struct Slider<'a> {
    name: &'a str,
    value: f64,
    range: RangeInclusive<f64>,
    step: f64,
    unit: &'a str,
    names: &'a [(f64, &'a str)],
    stops: bool,
    preview: Preview,
}

/// Whether a field stands in for the value.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Typing {
    Starts,
    Goes,
}

/// What came out of one pass of a [`Slider`].
pub struct SliderReply {
    /// That of the line, for the focus.
    pub response: Response,
    /// Another value, also while the knob is held.
    pub value: Option<f64>,
    /// The knob was let go, or the value came from the keys. A setting that must not change under
    /// the pointer keeps the old value until then: `value` is there in the same pass.
    pub done: bool,
}

impl<'a> Slider<'a> {
    /// A click on the value, or Enter, turns it into a field for a number.
    pub fn new(name: &'a str, value: f64, range: RangeInclusive<f64>, step: f64) -> Self {
        Self {
            name,
            value,
            range,
            step,
            unit: "",
            names: &[],
            stops: false,
            preview: Preview::Live,
        }
    }

    /// Named places at equal distances, in rising order, for values that grow by doubling. The
    /// value of the slider is always one of them. Nothing can be typed.
    pub fn with_stops(name: &'a str, value: f64, stops: &'a [(f64, &'a str)]) -> Self {
        let last = stops.len().saturating_sub(1) as f64;
        Self {
            names: stops,
            stops: true,
            ..Self::new(name, value, 0.0..=last, 1.0)
        }
    }

    /// Such as `%` or `ms`.
    pub fn unit(mut self, unit: &'a str) -> Self {
        self.unit = unit;
        self
    }

    /// Words in place of some values, such as `Never` for the highest one.
    pub fn words(mut self, words: &'a [(f64, &'a str)]) -> Self {
        self.names = words;
        self
    }

    #[doc(hidden)]
    pub fn preview(mut self, preview: Preview) -> Self {
        self.preview = preview;
        self
    }

    /// From a value to its place on the scale, which counts the stops when there are some.
    fn place_of(&self, value: f64) -> f64 {
        if !self.stops {
            return value.clamp(*self.range.start(), *self.range.end());
        }
        let distance = |(stop, _): &(f64, &str)| (stop - value).abs();
        let nearest = self
            .names
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| distance(a).total_cmp(&distance(b)));
        nearest.map_or(0.0, |(index, _)| index as f64)
    }

    /// The value at the step nearest to a place.
    fn value_at(&self, place: f64) -> f64 {
        let (low, high) = (*self.range.start(), *self.range.end());
        let steps = ((place - low) / self.step).round();
        let place = (low + steps * self.step).clamp(low, high);
        if self.stops {
            let stop = self.names.get(place as usize);
            stop.map_or(self.value, |(value, _)| *value)
        } else {
            rounded(place, decimals(self.step))
        }
    }

    fn text(&self, value: f64) -> String {
        let named = self.names.iter().find(|(known, _)| *known == value);
        match named {
            Some((_, name)) => (*name).to_owned(),
            None => with_unit(&number_text(value, decimals(self.step)), self.unit),
        }
    }

    pub fn show(self, ui: &mut Ui) -> SliderReply {
        let theme = Theme::of(ui.ctx());
        let color = theme.on(surface(ui));
        let style = TextStyle::Figure;
        let left = if self.stops {
            let widths = self.names.iter().map(|(_, name)| {
                let job = style.line(*name, color.text, f32::INFINITY);
                ui.painter().layout_job(job).size().x
            });
            widths.fold(0.0, f32::max).ceil() + space::S8
        } else {
            number::WIDTH
        };
        let height = theme.control_height();
        let size = vec2(left + space::S8 + LINE, height);
        let (rect, outer) = ui.allocate_exact_size(size, Sense::hover());
        let place = Rect::from_min_size(rect.min, vec2(left, height));
        let line = Rect::from_min_max(pos2(rect.right() - LINE, rect.top()), rect.max);

        let id = outer.id.with("line");
        let response = ui.interact(line, id, Sense::click_and_drag());
        let mut value = self.value;
        let mut done = false;
        if response.has_focus() {
            ui.memory_mut(|memory| {
                let filter = EventFilter {
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    ..Default::default()
                };
                memory.set_focus_lock_filter(id, filter);
            });
            let up = presses(ui, Key::ArrowRight)
                + presses(ui, Key::ArrowUp)
                + PAGE * presses(ui, Key::PageUp);
            let down = presses(ui, Key::ArrowLeft)
                + presses(ui, Key::ArrowDown)
                + PAGE * presses(ui, Key::PageDown);
            let by = up as f64 - down as f64;
            if by != 0.0 {
                value = self.value_at(self.place_of(value) + by * self.step);
            }
            if presses(ui, Key::Home) > 0 {
                value = self.value_at(*self.range.start());
            }
            if presses(ui, Key::End) > 0 {
                value = self.value_at(*self.range.end());
            }
            done = value != self.value;
        }
        let asked =
            |action| ui.input(|input| input.num_accesskit_action_requests(id, action)) as f64;
        let by = asked(Action::Increment) - asked(Action::Decrement);
        if by != 0.0 && ui.is_enabled() {
            value = self.value_at(self.place_of(value) + by * self.step);
            done = true;
        }

        let way = line.shrink2(vec2(KNOB, 0.0)).x_range();
        let (low, high) = (*self.range.start(), *self.range.end());
        let long = (high - low).max(f64::EPSILON);
        if let Some(pointer) = response.interact_pointer_pos() {
            let part = f64::from((pointer.x - way.min) / way.span()).clamp(0.0, 1.0);
            value = self.value_at(low + part * long);
            done = response.drag_stopped() || response.clicked();
        }

        // The value, or the field that stands in for it.
        let typing_key = outer.id.with("typing");
        let field = outer.id.with("field");
        let known: Option<Typing> = ui.data(|data| data.get_temp(typing_key));
        let typing = known.is_some();
        if !self.stops {
            let mut start = response.has_focus() && presses(ui, Key::Enter) > 0;
            if !typing {
                let shown = ui.interact(place, outer.id.with("value"), Sense::CLICK);
                let title = t!("kit-slider-type", name = self.name);
                shown.widget_info(|| {
                    WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), &title)
                });
                start |= shown.clicked();
                let look = theme.control(
                    surface(ui),
                    ControlKind::Quiet,
                    state(&shown, Preview::Live),
                );
                if shown.hovered() {
                    let back = place.shrink2(vec2(0.0, space::S4));
                    ui.painter().rect(
                        back,
                        radius::CONTROL,
                        look.fill,
                        look.border,
                        StrokeKind::Inside,
                    );
                }
            }
            if start {
                // The field comes in the next pass. In this one the click would take the focus away
                // from it again.
                ui.data_mut(|data| data.insert_temp(typing_key, Typing::Starts));
                ui.ctx().request_repaint();
            }
        }
        if known == Some(Typing::Starts) {
            ui.memory_mut(|memory| memory.request_focus(field));
            ui.data_mut(|data| data.insert_temp(typing_key, Typing::Goes));
        }
        if typing {
            let number = NumberField::new(self.name, self.value, self.range.clone())
                .step(self.step)
                .unit(self.unit);
            let reply = number.show_in(ui, place, field);
            if let Some(typed) = reply.value {
                value = typed;
                done = true;
            }
            if !reply.response.has_focus() {
                ui.data_mut(|data| data.remove::<Typing>(typing_key));
                ui.ctx().request_repaint();
                let end = ui
                    .input(|input| input.key_pressed(Key::Enter) || input.key_pressed(Key::Escape));
                if end {
                    response.request_focus();
                }
            }
        } else {
            let text = self.text(value);
            let galley = style.line(text, color.text, left - space::S8);
            let galley = ui.painter().layout_job(galley);
            let right = place.right() - if self.stops { 0.0 } else { space::S8 };
            let at = pos2(
                right - galley.size().x,
                place.center().y - galley.size().y / 2.0,
            );
            ui.painter().galley(at, galley, color.text);
        }

        self.paint(ui, &theme, &response, line, value);
        response.widget_info(|| WidgetInfo::slider(ui.is_enabled(), value, self.name));
        ui.ctx().accesskit_node_builder(id, |node| {
            node.set_value(self.text(value));
            node.add_action(Action::Increment);
            node.add_action(Action::Decrement);
            if !self.stops {
                node.set_min_numeric_value(low);
                node.set_max_numeric_value(high);
                node.set_numeric_value_step(self.step);
            }
        });
        let value = (value != self.value).then_some(value);
        SliderReply {
            response,
            value,
            done,
        }
    }

    fn paint(&self, ui: &Ui, theme: &Theme, response: &Response, line: Rect, value: f64) {
        let color = theme.on(surface(ui));
        let (low, high) = (*self.range.start(), *self.range.end());
        let way = line.shrink2(vec2(KNOB, 0.0)).x_range();
        let x_of = |place: f64| {
            let part = (place - low) / (high - low).max(f64::EPSILON);
            way.min + way.span() * part.clamp(0.0, 1.0) as f32
        };
        let knob = x_of(self.place_of(value));
        let middle = line.center().y;
        let painter = ui.painter();
        let bar = Rect::from_center_size(line.center(), vec2(LINE, THICK));
        painter.rect_filled(bar, CornerRadius::ZERO, color.line);
        let filled = Rect::from_x_y_ranges(bar.left()..=knob, bar.y_range());
        painter.rect_filled(filled, CornerRadius::ZERO, color.accent);
        if self.stops {
            for index in 0..self.names.len() {
                let center = pos2(x_of(index as f64), middle);
                let ink = if center.x <= knob {
                    color.accent
                } else {
                    color.line_strong
                };
                let mark = Rect::from_center_size(center, vec2(MARK, 2.0 * THICK));
                painter.rect_filled(mark, CornerRadius::ZERO, ink);
            }
        }
        let ink = match state(response, self.preview) {
            ControlState::Rest => color.text_secondary,
            ControlState::Hover | ControlState::Pressed => color.text,
        };
        let center = pos2(knob, middle);
        painter.circle_filled(center, KNOB, ink);
        if self.preview == Preview::Pressed || response.is_pointer_button_down_on() {
            painter.circle_filled(center, KNOB / 2.0, color.pressed);
        }
        let focus = response.has_focus() && last_input_was_key(ui.ctx());
        if focus || shows_focus(response, self.preview) {
            let ring = Stroke::new(RING, accent(ui));
            painter.circle_stroke(center, KNOB + 1.5 * RING, ring);
        }
    }
}

#[cfg(test)]
mod tests {
    use egui::{Role, ScrollArea};
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable as _;

    use super::*;
    use crate::theme::install_bundled_fonts;

    #[derive(Default)]
    struct State {
        value: f64,
        /// The values and whether each was the last of its movement.
        got: Vec<(f64, bool)>,
        scrolled: f32,
    }

    fn harness(stops: bool) -> Harness<'static, State> {
        let show = move |ui: &mut Ui, state: &mut State| {
            const STOPS: &[(f64, &str)] = &[(1.0, "1 GB"), (5.0, "5 GB"), (0.0, "No limit")];
            let slider = if stops {
                Slider::with_stops("Space", state.value, STOPS)
            } else {
                Slider::new("Speed", state.value, 0.0..=100.0, 5.0).unit("%")
            };
            let area = ScrollArea::vertical().max_height(100.0).show(ui, |ui| {
                let reply = slider.show(ui);
                if let Some(value) = reply.value {
                    state.value = value;
                }
                if reply.value.is_some() || reply.done {
                    state.got.push((state.value, reply.done));
                }
                ui.add_space(400.0);
            });
            state.scrolled = area.state.clamped_offset().y;
        };
        Harness::builder()
            .with_context_setup(|ctx| {
                install_bundled_fonts(ctx);
                Theme::default().apply(ctx);
            })
            .build_ui_state(show, State::default())
    }

    fn press(harness: &mut Harness<'static, State>, key: Key) -> f64 {
        harness.key_press(key);
        harness.run();
        harness.state().value
    }

    #[test]
    fn the_keys_move_it() {
        let mut harness = harness(false);
        press(&mut harness, Key::Tab);
        assert_eq!(press(&mut harness, Key::ArrowRight), 5.0);
        assert_eq!(press(&mut harness, Key::PageUp), 30.0);
        assert_eq!(press(&mut harness, Key::ArrowDown), 25.0);
        assert_eq!(press(&mut harness, Key::End), 100.0);
        assert_eq!(press(&mut harness, Key::ArrowRight), 100.0);
        assert_eq!(press(&mut harness, Key::Home), 0.0);
        assert!(harness.state().got.iter().all(|(_, done)| *done));
    }

    #[test]
    fn a_drag_gives_values_and_its_end() {
        let mut harness = harness(false);
        let line = harness.get_by_role_and_label(Role::Slider, "Speed").rect();
        harness.drag_at(line.left_center());
        harness.run();
        harness.hover_at(line.center());
        harness.run();
        harness.drop_at(line.center());
        harness.run();
        let got = &harness.state().got;
        assert_eq!(got.last(), Some(&(50.0, true)), "{got:?}");
        assert_eq!(got.iter().filter(|(_, done)| *done).count(), 1);
    }

    #[test]
    fn the_value_can_be_typed() {
        let mut harness = harness(false);
        harness.get_by_label("Type a value for Speed").click();
        harness.run();
        harness
            .get_by_role_and_label(Role::TextInput, "Speed")
            .type_text("42");
        harness.run();
        assert_eq!(press(&mut harness, Key::Enter), 42.0);
        assert!(
            harness
                .get_by_role_and_label(Role::Slider, "Speed")
                .is_focused()
        );
        // Enter opens the field for the keyboard.
        press(&mut harness, Key::Enter);
        assert!(
            harness
                .query_by_role_and_label(Role::TextInput, "Speed")
                .is_some()
        );
        assert_eq!(press(&mut harness, Key::Escape), 42.0);
    }

    #[test]
    fn stops_have_names_and_no_field() {
        let mut harness = harness(true);
        assert!(harness.query_by_label("Type a value for Space").is_none());
        press(&mut harness, Key::Tab);
        assert_eq!(press(&mut harness, Key::Home), 1.0);
        assert_eq!(press(&mut harness, Key::ArrowRight), 5.0);
        let slider = harness.get_by_role_and_label(Role::Slider, "Space");
        assert_eq!(slider.value().as_deref(), Some("5 GB"));
        assert_eq!(press(&mut harness, Key::End), 0.0);
    }

    #[test]
    fn the_wheel_scrolls_the_page() {
        let mut harness = harness(false);
        let slider = harness.get_by_role_and_label(Role::Slider, "Speed");
        slider.hover();
        harness.run();
        harness.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            source: egui::MouseWheelSource::Wheel,
            delta: vec2(0.0, -2.0),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
        });
        harness.run();
        assert_eq!(harness.state().value, 0.0);
        assert!(harness.state().scrolled > 0.0);
    }
}
