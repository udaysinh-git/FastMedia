//! The bar at the lower edge of the viewer. A media view describes it, the bar draws it and returns
//! the names of commands.

use std::ops::RangeInclusive;
use std::time::Duration;

use egui::{
    Align, CornerRadius, Layout, Rect, Response, Sense, Ui, UiBuilder, WidgetInfo, pos2, vec2,
};

use crate::theme::{
    ControlKind, Icon, RING, Surface, TextStyle, Theme, icon, on_surface, radius, size, space,
    surface,
};
use crate::timeline::{TimelineEvent, TimelineModel, clock, exact, time_text, timeline, wheel};
use crate::widgets::{
    Button, IconButton, Menu, MenuEntry, NumberField, accent, last_input_was_key, tooltip,
};
use crate::{t, text_id};

/// The widest it gets.
pub const WIDTH: f32 = 880.0;
const PADDING: f32 = space::S12;
const ROW: f32 = size::PLAY_BUTTON;
/// From here on the menus have a text in place of an icon.
const WIDE: f32 = 620.0;
/// Below this the sliders go.
const NARROW: f32 = 460.0;
const SLIDER: f32 = 96.0;
const SCRUBBER: f32 = 160.0;
const NUMBER: f32 = 64.0;
const KNOB: f32 = 5.0;

/// Built anew for each pass of egui. An empty model shows no bar.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ControllerModel {
    pub timeline: Option<Track>,
    /// From left to right.
    pub controls: Vec<Control>,
}

/// The timeline with its commands. Each gets seconds as its argument.
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub model: TimelineModel,
    pub scrub: &'static str,
    pub seek: &'static str,
    /// For the wheel, from the present position.
    pub step: &'static str,
    /// Seconds of a notch.
    pub notch: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Control {
    Button(ControlButton),
    Slider(ControlSlider),
    Menu(ControlMenu),
    /// A button that a narrow bar leaves out.
    Extra(ControlButton),
    /// Like a slider, but wide, for the frames of an animation.
    Scrubber(ControlSlider),
    /// A number that the user can type.
    Number(ControlNumber),
    /// Changes with the time: `12 / 48`.
    Text(ControlText),
    /// Between two groups.
    Gap,
    /// Everything behind it stands at the right end.
    Fill,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ControlButton {
    pub command: &'static str,
    pub icon: Icon,
    pub title: String,
    pub key: Option<String>,
    /// The play button.
    pub large: bool,
    /// For a switch.
    pub on: Option<bool>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ControlSlider {
    /// The command that gets the new value as its argument.
    pub command: &'static str,
    /// The command for the wheel, which gets the change.
    pub step: &'static str,
    /// Of a notch.
    pub notch: f32,
    pub title: String,
    pub value: f32,
    pub range: RangeInclusive<f32>,
    /// Values that a drag can reach in each 1. With 20 it goes in steps of 0.05.
    pub parts: f32,
    /// The value has no effect now, as with a volume while the sound is off.
    pub idle: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ControlMenu {
    pub title: String,
    /// On the button. Without an icon it always shows.
    pub text: String,
    pub icon: Option<Icon>,
    pub entries: Vec<MenuEntry<ControlAction>>,
    /// Above the entries, for any value between them.
    pub slider: Option<ControlSlider>,
}

/// A field with a whole number.
#[derive(Clone, Debug, PartialEq)]
pub struct ControlNumber {
    /// Gets what was typed as its argument.
    pub command: &'static str,
    pub title: String,
    pub value: f64,
    pub range: RangeInclusive<f64>,
    pub unit: &'static str,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ControlText {
    /// For screen readers and the tooltip.
    pub title: String,
    pub text: String,
    /// The longest text that can stand here, so that nothing moves while it changes.
    pub longest: String,
}

/// A command with its argument.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ControlAction {
    pub command: &'static str,
    pub arg: Option<String>,
}

/// What came out of one pass.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ControllerOutput {
    pub actions: Vec<ControlAction>,
    /// It is dragged, a menu is open or a key has the focus on it, so it must not hide.
    pub busy: bool,
    pub timeline: Option<Rect>,
    /// The time under the pointer, over the timeline.
    pub hover: Option<Duration>,
    pub play: Option<Rect>,
    /// The buttons of the menus, by the titles of these.
    pub menus: Vec<(String, Rect)>,
}

impl ControllerModel {
    pub fn is_empty(&self) -> bool {
        self.timeline.is_none() && self.controls.is_empty()
    }

    /// 88, or 48 for a bar without a timeline.
    pub fn height(&self) -> f32 {
        match self.timeline {
            Some(_) => PADDING + crate::timeline::HEIGHT + ROW + PADDING,
            None => ROW + space::S8,
        }
    }
}

impl ControlAction {
    pub fn new(command: &'static str) -> Self {
        Self { command, arg: None }
    }

    pub fn with(command: &'static str, arg: impl ToString) -> Self {
        Self {
            command,
            arg: Some(arg.to_string()),
        }
    }
}

/// Draws the bar into a plate of this width.
pub fn controller(ui: &mut Ui, model: &ControllerModel, width: f32) -> ControllerOutput {
    let theme = Theme::of(ui.ctx());
    let mut out = ControllerOutput::default();
    let room = vec2(width, model.height());
    let (rect, _) = ui.allocate_exact_size(room, Sense::hover());
    // Its border lies inside of this size.
    let frame = theme.plate(0.0);
    let inner = rect.shrink(frame.stroke.width);
    ui.painter().add(frame.paint(inner));
    let popup_was_open = ui.ctx().any_popup_open();
    on_surface(ui, Surface::Overlay, |ui| {
        let mut row = rect.shrink2(vec2(PADDING, 0.0));
        if let Some(track) = &model.timeline {
            row.min.y += PADDING;
            let line = Rect::from_min_size(row.min, vec2(row.width(), crate::timeline::HEIGHT));
            show_track(ui, track, line, rect.top() - space::S4, &mut out);
            row.min.y = line.bottom();
        } else {
            row.min.y += space::S4;
        }
        row.max.y = row.min.y + ROW;
        show_controls(ui, &model.controls, row, &mut out);
    });
    if !popup_was_open && ui.rect_contains_pointer(rect) {
        turn_wheel(ui, model, &mut out);
    }
    out.busy |= ui.ctx().any_popup_open();
    out
}

fn child(ui: &mut Ui, name: &str, rect: Rect, layout: Layout) -> Ui {
    let builder = UiBuilder::new().id_salt(name).max_rect(rect).layout(layout);
    let mut child = ui.new_child(builder);
    child.spacing_mut().item_spacing = vec2(space::S4, 0.0);
    child
}

fn watch(response: &Response, out: &mut ControllerOutput) {
    out.busy |= response.is_pointer_button_down_on()
        || response.has_focus() && last_input_was_key(&response.ctx);
}

fn show_track(ui: &mut Ui, track: &Track, rect: Rect, label: f32, out: &mut ControllerOutput) {
    let model = &track.model;
    let mut ui = child(ui, "timeline", rect, Layout::left_to_right(Align::Center));
    ui.spacing_mut().item_spacing.x = space::S8;
    let measure = |ui: &Ui, text: &str| {
        let job = TextStyle::Figure.line(text, egui::Color32::PLACEHOLDER, f32::INFINITY);
        ui.painter().layout_job(job).size().x.ceil()
    };
    // Room for the longest text of each side, so the line stays where it is while time passes.
    let length = model.length;
    let side =
        measure(&ui, &exact(length)).max(measure(&ui, &format!("-{}", clock(length, length))));
    let ends = 2.0 * (side + space::S8);
    let line = (rect.width() - ends).max(0.0);

    // The line comes first, since the time follows a drag of it.
    let place = Rect::from_min_size(
        pos2(rect.left() + side + space::S8, rect.top()),
        vec2(line, rect.height()),
    );
    let mut middle = child(&mut ui, "line", place, Layout::left_to_right(Align::Center));
    let shown = timeline(&mut middle, model, label);
    watch(&shown.response, out);
    out.timeline = Some(place);
    out.hover = shown.hover;
    if let Some(event) = shown.event {
        let (command, to) = match event {
            TimelineEvent::Scrub(to) => (track.scrub, to),
            TimelineEvent::Seek(to) => (track.seek, to),
        };
        let to = format!("{:.3}", to.as_secs_f64());
        out.actions.push(ControlAction::with(command, to));
    }
    let position = shown.position;
    time_text(
        &mut ui,
        side,
        text_id!("playback-position").text().as_str(),
        |other| {
            if other {
                exact(position)
            } else {
                clock(position, length)
            }
        },
    );
    ui.add_space(line);
    time_text(
        &mut ui,
        side,
        text_id!("playback-length").text().as_str(),
        |other| match (length, other) {
            (Duration::ZERO, _) => String::new(),
            (_, true) => format!("-{}", clock(length.saturating_sub(position), length)),
            (_, false) => clock(length, length),
        },
    );
}

fn show_controls(ui: &mut Ui, controls: &[Control], row: Rect, out: &mut ControllerOutput) {
    let cut = controls.iter().position(|one| *one == Control::Fill);
    let (left, right) = controls.split_at(cut.unwrap_or(controls.len()));
    let width = row.width();
    let layout = Layout::left_to_right(Align::Center);
    let mut start = child(ui, "left", row, layout);
    for control in left {
        show_control(&mut start, control, width, out);
    }
    let layout = Layout::right_to_left(Align::Center);
    let mut end = child(ui, "right", row, layout);
    for control in right.iter().rev() {
        show_control(&mut end, control, width, out);
    }
}

fn show_control(ui: &mut Ui, control: &Control, width: f32, out: &mut ControllerOutput) {
    match control {
        Control::Fill => {}
        Control::Gap => ui.add_space(space::S12),
        Control::Button(button) => {
            let mut icon = IconButton::new(button.icon, &button.title).key(button.key.as_deref());
            if button.large {
                icon = icon.large();
            }
            if let Some(on) = button.on {
                icon = icon.on(on);
            }
            let response = ui.add(icon);
            watch(&response, out);
            if button.large {
                out.play = Some(response.rect);
            }
            if response.clicked() {
                out.actions.push(ControlAction::new(button.command));
            }
        }
        Control::Extra(button) => {
            if width >= WIDE {
                show_control(ui, &Control::Button(button.clone()), width, out);
            }
        }
        Control::Slider(slider) => {
            if width >= NARROW {
                let title = t!("view-percent", value = format!("{:.0}", slider.value));
                show_slider(ui, slider, SLIDER, &title, out);
            }
        }
        Control::Scrubber(slider) => {
            if width >= WIDE {
                let value = format!("{:.0}", slider.value);
                show_slider(ui, slider, SCRUBBER, &value, out);
            }
        }
        Control::Number(number) => {
            let field = NumberField::new(&number.title, number.value, number.range.clone());
            let reply = field.unit(number.unit).width(NUMBER).show(ui);
            out.busy |= reply.response.has_focus();
            tooltip(&reply.response, &number.title, None);
            if let Some(value) = reply.value {
                out.actions.push(ControlAction::with(number.command, value));
            }
        }
        Control::Text(text) => {
            if width >= NARROW {
                show_text(ui, text);
            }
        }
        Control::Menu(menu) => {
            let response = match menu.icon {
                Some(icon) if width < WIDE => ui.add(IconButton::new(icon, &menu.title)),
                _ => {
                    let button = Button::new(&menu.text).kind(ControlKind::Quiet);
                    let response = ui.add(button);
                    response
                        .widget_info(|| WidgetInfo::labeled(egui::Role::Button, true, &menu.title));
                    if menu.title != menu.text {
                        tooltip(&response, &menu.title, None);
                    }
                    response
                }
            };
            watch(&response, out);
            out.menus.push((menu.title.clone(), response.rect));
            let chosen = Menu::button(&response).name(&menu.title);
            let above = |ui: &mut Ui| {
                if let Some(slider) = &menu.slider {
                    let width = size::MENU_MIN.max(ui.available_width());
                    show_slider(ui, slider, width, &menu.text, out);
                }
            };
            let chosen = chosen.show_below(&menu.entries, above).cloned();
            out.actions.extend(chosen);
        }
    }
}

fn show_text(ui: &mut Ui, text: &ControlText) {
    let color = Theme::of(ui.ctx()).on(surface(ui)).text_secondary;
    let layout = |ui: &Ui, text: &str| {
        let job = TextStyle::Figure.line(text, color, f32::INFINITY);
        ui.painter().layout_job(job)
    };
    let width = layout(ui, &text.longest).size().x.ceil();
    let galley = layout(ui, &text.text);
    let room = vec2(width.max(galley.size().x), galley.size().y);
    let (rect, response) = ui.allocate_exact_size(room, Sense::hover());
    let name = format!("{}: {}", text.title, text.text);
    response.widget_info(|| WidgetInfo::labeled(egui::Role::Label, true, &name));
    let left = rect.right() - galley.size().x;
    ui.painter().galley(pos2(left, rect.top()), galley, color);
    tooltip(&response, &text.title, None);
}

fn show_slider(
    ui: &mut Ui,
    slider: &ControlSlider,
    width: f32,
    value_text: &str,
    out: &mut ControllerOutput,
) {
    let theme = Theme::of(ui.ctx());
    let color = theme.on(surface(ui));
    let room = vec2(width, theme.control_height());
    let (rect, response) = ui.allocate_exact_size(room, Sense::click_and_drag());
    let line = Rect::from_center_size(rect.center(), vec2(width - 2.0 * KNOB, 4.0));
    let (low, high) = (*slider.range.start(), *slider.range.end());
    let mut value = slider.value.clamp(low, high);
    if let Some(pointer) = response.interact_pointer_pos() {
        let part = (pointer.x - line.left()) / line.width();
        let near = |value: f32| (value * slider.parts).round() / slider.parts;
        value = near(low + (high - low) * part.clamp(0.0, 1.0));
        if value != near(slider.value) {
            out.actions.push(ControlAction::with(slider.command, value));
        }
    }
    watch(&response, out);
    let title = &slider.title;
    response.widget_info(|| WidgetInfo::slider(true, f64::from(value), title));
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_min_numeric_value(low.into());
        node.set_max_numeric_value(high.into());
        node.set_value(value_text);
    });
    let knob = line.left() + line.width() * (value - low) / (high - low);
    let (ink, filled) = if slider.idle {
        (color.text_muted, color.line)
    } else {
        (color.text, color.text_secondary)
    };
    let painter = ui.painter();
    painter.rect_filled(line, 0.0, color.line);
    let part = Rect::from_x_y_ranges(line.left()..=knob, line.y_range());
    painter.rect_filled(part, 0.0, filled);
    // The volume of the file, when the slider goes further.
    if high > 100.0 && low < 100.0 {
        let at = line.left() + line.width() * (100.0 - low) / (high - low);
        let mark = Rect::from_center_size(pos2(at, line.center().y), vec2(2.0, 10.0));
        painter.rect_filled(mark, 0.0, color.text_muted);
    }
    painter.circle_filled(pos2(knob, line.center().y), KNOB, ink);
    if response.has_focus() && last_input_was_key(ui.ctx()) {
        let ring = egui::Stroke::new(RING, accent(ui));
        let corners = CornerRadius::same(radius::CONTROL as u8);
        painter.rect_stroke(rect, corners, ring, egui::StrokeKind::Inside);
    }
    tooltip(&response, title, None);
}

/// Over the timeline the wheel seeks, everywhere else on the bar it does what the slider does.
fn turn_wheel(ui: &Ui, model: &ControllerModel, out: &mut ControllerOutput) {
    let notches = wheel(ui);
    if notches == 0.0 {
        return;
    }
    let on_line = out
        .timeline
        .is_some_and(|line| ui.rect_contains_pointer(line));
    let sliders = |control: &Control| match control {
        Control::Slider(slider) | Control::Scrubber(slider) => Some((slider.step, slider.notch)),
        _ => None,
    };
    let target = match &model.timeline {
        Some(track) if on_line => Some((track.step, track.notch)),
        _ => model.controls.iter().find_map(sliders),
    };
    if let Some((command, notch)) = target {
        let by = format!("{:.2}", notches * notch);
        out.actions.push(ControlAction::with(command, by));
    }
}

/// The icon of a volume.
pub fn volume_icon(muted: bool) -> Icon {
    if muted {
        icon::SPEAKER_SLASH
    } else {
        icon::SPEAKER_HIGH
    }
}

#[cfg(test)]
mod tests {
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable as _;

    use super::*;
    use crate::theme::install_bundled_fonts;

    fn model() -> ControllerModel {
        ControllerModel {
            timeline: Some(Track {
                model: TimelineModel {
                    position: Duration::from_secs(25),
                    length: Duration::from_secs(100),
                    ..TimelineModel::default()
                },
                scrub: "scrub",
                seek: "seek",
                step: "step",
                notch: 5.0,
            }),
            controls: vec![
                Control::Button(ControlButton {
                    command: "toggle",
                    icon: icon::PLAY_FILL,
                    title: "Play".into(),
                    key: None,
                    large: true,
                    on: None,
                }),
                Control::Slider(ControlSlider {
                    parts: 1.0,
                    command: "set_volume",
                    step: "volume",
                    notch: 2.0,
                    title: "Volume".into(),
                    value: 100.0,
                    range: 0.0..=100.0,
                    idle: false,
                }),
                Control::Fill,
                Control::Menu(ControlMenu {
                    slider: None,
                    title: "Audio".into(),
                    text: "Audio".into(),
                    icon: None,
                    entries: vec![MenuEntry::item(ControlAction::with("track", 2), "Second")],
                }),
            ],
        }
    }

    type State = (Vec<ControlAction>, ControllerOutput);

    fn harness() -> Harness<'static, State> {
        let model = model();
        Harness::builder()
            .with_size(vec2(900.0, 400.0))
            .with_context_setup(|ctx| {
                install_bundled_fonts(ctx);
                Theme::default().apply(ctx);
            })
            .build_ui_state(
                move |ui, state: &mut State| {
                    ui.add_space(120.0);
                    state.1 = controller(ui, &model, 800.0);
                    state.0.extend(state.1.actions.iter().cloned());
                },
                State::default(),
            )
    }

    fn seconds(action: &ControlAction) -> f64 {
        action.arg.as_deref().unwrap().parse().unwrap()
    }

    #[test]
    fn a_click_on_the_line_seeks_there() {
        let mut harness = harness();
        let line = harness.state().1.timeline.unwrap();
        harness.drag_at(line.center());
        harness.run();
        assert!(harness.state().1.busy);
        harness.drop_at(line.center());
        harness.run();
        let actions = &harness.state().0;
        assert_eq!(actions.len(), 1, "{actions:?}");
        assert_eq!(actions[0].command, "seek");
        assert!((seconds(&actions[0]) - 50.0).abs() < 0.2);
        assert!(!harness.state().1.busy);
    }

    #[test]
    fn a_drag_scrubs_and_its_end_seeks() {
        let mut harness = harness();
        let line = harness.state().1.timeline.unwrap();
        harness.drag_at(line.left_center());
        harness.run();
        harness.hover_at(line.center());
        harness.run();
        harness.drop_at(line.right_center());
        harness.run();
        let actions = &harness.state().0;
        assert_eq!(actions.first().unwrap().command, "scrub", "{actions:?}");
        let last = actions.last().unwrap();
        assert_eq!(last.command, "seek");
        assert!((seconds(last) - 100.0).abs() < 0.2);
    }

    #[test]
    fn buttons_and_menus_give_commands() {
        let mut harness = harness();
        harness.get_by_label("Play").click();
        harness.run();
        harness.get_by_label("Audio").click();
        harness.run();
        assert!(harness.state().1.busy, "a menu is open");
        harness.get_by_label("Second").click();
        harness.run();
        let wanted = [
            ControlAction::new("toggle"),
            ControlAction::with("track", 2),
        ];
        assert_eq!(harness.state().0, wanted);
    }

    #[test]
    fn a_typed_number_goes_to_its_command() {
        let model = ControllerModel {
            timeline: None,
            controls: vec![Control::Number(ControlNumber {
                command: "zoom_to",
                title: "Zoom".into(),
                value: 21.0,
                range: 2.0..=6400.0,
                unit: "%",
            })],
        };
        let mut harness = Harness::builder()
            .with_size(vec2(900.0, 200.0))
            .with_context_setup(|ctx| {
                install_bundled_fonts(ctx);
                Theme::default().apply(ctx);
            })
            .build_ui_state(
                move |ui, actions: &mut Vec<ControlAction>| {
                    actions.extend(controller(ui, &model, 800.0).actions);
                },
                Vec::new(),
            );
        harness.key_press(egui::Key::Tab);
        harness.run();
        let field = harness.get_by_role_and_label(egui::Role::TextInput, "Zoom");
        field.type_text("150");
        harness.run();
        harness.key_press(egui::Key::Enter);
        harness.run();
        assert_eq!(
            harness.state().first(),
            Some(&ControlAction::with("zoom_to", 150))
        );
    }
}
