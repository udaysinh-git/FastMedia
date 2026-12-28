//! The control of a setting, by its kind, and its value as text.

use egui::{Align, Color32, Id, Layout, Response, Ui, vec2};
use fm_config::SettingValue;
use fm_config::schema::{Kind, Look, Setting, Unit};
use fm_motion::{MotionMode, Step};
use fm_ui::theme::{Canvas, TextRole, TextStyle, Theme, named_accent, size, space};
use fm_ui::widgets::{
    ListAction, NumberField, OrderedList, PathAction, PathField, Segments, Select, Slider, Swatch,
    Swatches, Text, TextField, TickList, Toggle,
};
use fm_ui::{t, text};

use super::{SettingsPage, Values};

const NUMBER: f32 = 104.0;
const PATH: f32 = 340.0;
const LIST: f32 = 320.0;
const TEXT: f32 = 220.0;

/// Draws the control and tells the page what the user wants. Returns what takes the focus.
pub(super) fn show(
    ui: &mut Ui,
    page: &mut SettingsPage,
    values: &Values,
    setting: &'static Setting,
    step: Step,
) -> Option<Response> {
    let value = values.get(setting.key)?;
    let title = text::format(&setting.text_id(), &[]);
    let name = |choice: &str| text::format(&setting.choice_id(choice), &[]);
    match (setting.kind, value) {
        (Kind::Toggle, SettingValue::On(on)) => {
            let mut on = *on;
            let response = ui.add(Toggle::new(&title, &mut on));
            if response.changed() {
                page.change(values, setting, SettingValue::On(on), true);
            }
            Some(response)
        }
        (Kind::Choice(names, look), SettingValue::Text(chosen)) => {
            let titles: Vec<_> = names.iter().map(|choice| name(choice)).collect();
            let titles: Vec<&str> = titles.iter().map(String::as_str).collect();
            let at = names.iter().position(|choice| choice == chosen);
            let at = at.unwrap_or(0);
            let reply = match look {
                Look::Select => {
                    let select = Select::new(&title, &titles, at).without_label();
                    select.width(room(ui, &titles)).pick(ui)
                }
                Look::Segments => Segments::new(&title, &titles, at).show(ui),
                Look::Swatches => {
                    let theme = Theme::of(ui.ctx());
                    let named = names.iter().zip(&titles);
                    let swatches: Vec<_> = named
                        .map(|(choice, name)| Swatch {
                            color: color(choice, &theme),
                            name,
                        })
                        .collect();
                    Swatches::new(&title, &swatches, at).show(ui)
                }
            };
            if let Some(choice) = reply.value.and_then(|index| names.get(index)) {
                let value = SettingValue::Text((*choice).to_owned());
                page.change(values, setting, value, true);
            }
            Some(reply.response)
        }
        (Kind::Place { names, file }, SettingValue::Text(chosen)) => {
            let mut titles: Vec<_> = names.iter().map(|choice| name(choice)).collect();
            let known = names.iter().position(|choice| choice == chosen);
            if known.is_none() {
                let ctx = ui.ctx().clone();
                let is_gone = page.gone.is_gone(chosen, move || ctx.request_repaint());
                titles.push(if is_gone {
                    t!("kit-path-missing", path = chosen.as_str())
                } else {
                    chosen.clone()
                });
            }
            titles.push(if file {
                t!("settings-other-file")
            } else {
                t!("settings-other-folder")
            });
            let titles: Vec<&str> = titles.iter().map(String::as_str).collect();
            let at = known.unwrap_or(names.len());
            let reply = Select::new(&title, &titles, at).without_label().pick(ui);
            if let Some(index) = reply.value {
                match names.get(index) {
                    Some(choice) => {
                        let value = SettingValue::Text((*choice).to_owned());
                        page.change(values, setting, value, true);
                    }
                    None => page.picked.ask(ui.ctx(), setting.key, !file),
                }
            }
            Some(reply.response)
        }
        (Kind::Ticks(names), SettingValue::List(ticked)) => {
            let titles: Vec<_> = names.iter().map(|choice| name(choice)).collect();
            let titles: Vec<&str> = titles.iter().map(String::as_str).collect();
            let is_on = |choice: &str| ticked.iter().any(|one| one == choice);
            let on: Vec<_> = names.iter().map(|choice| is_on(choice)).collect();
            let reply = TickList::new(&title, &titles, &on).show(ui);
            if let Some(index) = reply.value {
                let after = names.iter().zip(&on).enumerate();
                let after = after.filter(|(at, (_, on))| **on != (*at == index));
                let list = after.map(|(_, (choice, _))| (*choice).to_owned());
                let value = SettingValue::List(list.collect());
                page.change(values, setting, value, true);
            }
            Some(reply.response)
        }
        (
            Kind::Number {
                least,
                most,
                step,
                unit,
                typed,
            },
            SettingValue::Number(value),
        ) => {
            let scale = scale(unit);
            let shown = plain(value * scale);
            let range = plain(least * scale)..=plain(most * scale);
            let step = plain(step * scale);
            let unit = unit_text(unit);
            let words = words(setting, scale);
            if typed {
                let field = NumberField::new(&title, shown, range).step(step);
                let reply = field.unit(&unit).width(NUMBER).show(ui);
                if let Some(value) = reply.value {
                    let value = SettingValue::Number(plain(value / scale));
                    page.change(values, setting, value, true);
                }
                if let Some((_, word)) = words.iter().find(|(value, _)| *value == shown) {
                    ui.add_space(space::S8);
                    let word = Text::new(word).role(TextRole::Secondary);
                    ui.add(word.style(TextStyle::Small));
                }
                return Some(reply.response);
            }
            let words: Vec<_> = words.iter().map(|(at, word)| (*at, &**word)).collect();
            let slider = Slider::new(&title, shown, range, step).unit(&unit);
            let reply = slider.words(&words).show(ui);
            slide(page, values, setting, *value, scale, &reply);
            Some(reply.response)
        }
        (Kind::Stops(stops, _), SettingValue::Number(value)) => {
            let named = stops.iter().map(|stop| (*stop, number(setting, *stop)));
            let named: Vec<_> = named.collect();
            let named: Vec<_> = named.iter().map(|(at, word)| (*at, &**word)).collect();
            let reply = Slider::with_stops(&title, *value, &named).show(ui);
            slide(page, values, setting, *value, 1.0, &reply);
            Some(reply.response)
        }
        (Kind::Folder | Kind::File, SettingValue::Text(path)) => {
            let usual = text::lookup(&setting.choice_id(""), &[]);
            let empty = usual.unwrap_or_else(|| t!("settings-empty-path"));
            let ctx = ui.ctx().clone();
            let missing = page.gone.is_gone(path, move || ctx.request_repaint());
            let field = PathField::new(&title, path).empty(&empty).width(PATH);
            let field = field.missing(missing);
            let reply = field.show(ui);
            match reply.value {
                Some(PathAction::Choose) => {
                    let folder = setting.kind == Kind::Folder;
                    page.picked.ask(ui.ctx(), setting.key, folder);
                }
                Some(PathAction::Open) => reveal(path),
                None => {}
            }
            Some(reply.response)
        }
        (Kind::Text, SettingValue::Text(value)) => {
            let draft = page.drafts.get(setting.key).cloned();
            let mut typed = draft.unwrap_or_else(|| value.clone());
            let id = Id::unique(("setting", setting.key));
            let field = TextField::new(id, &title, &mut typed).without_label();
            let response = field.width(TEXT).show(ui);
            if response.lost_focus() {
                page.drafts.remove(setting.key);
                let given_up = ui.input(|input| input.key_pressed(egui::Key::Escape));
                if !given_up {
                    let value = SettingValue::Text(typed.trim().to_owned());
                    page.change(values, setting, value, true);
                }
            } else if response.has_focus() {
                page.drafts.insert(setting.key, typed);
            }
            Some(response)
        }
        (Kind::List { most, folders }, SettingValue::List(items)) => {
            let parts = Layout::top_down(Align::Min);
            let room = vec2(LIST.min(ui.available_width()), 0.0);
            let shown = ui.allocate_ui_with_layout(room, parts, |ui| {
                list(
                    ui, page, values, setting, &title, items, most, folders, step,
                )
            });
            Some(shown.inner)
        }
        _ => None,
    }
}

/// The width in which each choice fits. The usual one is enough for most.
fn room(ui: &Ui, titles: &[&str]) -> f32 {
    let width = |title: &&str| {
        let line = TextStyle::Body.line(*title, Color32::PLACEHOLDER, f32::INFINITY);
        ui.painter().layout_job(line).size().x
    };
    let widest = titles.iter().map(width).fold(0.0, f32::max);
    (widest + space::S24 + size::ICON_ROW).ceil().max(TEXT)
}

fn slide(
    page: &mut SettingsPage,
    values: &Values,
    setting: &'static Setting,
    old: f64,
    scale: f64,
    reply: &fm_ui::widgets::SliderReply,
) {
    let value = reply.value.map_or(old, |value| plain(value / scale));
    // The page would grow under the pointer.
    let waits = setting.key == "appearance.ui_scale";
    if reply.done || reply.value.is_some() && !waits {
        page.change(values, setting, SettingValue::Number(value), reply.done);
    }
}

#[expect(clippy::too_many_arguments, reason = "the parts of one list")]
fn list(
    ui: &mut Ui,
    page: &mut SettingsPage,
    values: &Values,
    setting: &'static Setting,
    title: &str,
    items: &[String],
    most: usize,
    folders: bool,
    step: Step,
) -> Response {
    let empty = t!("settings-empty-list");
    let add = t!("settings-add");
    let mut list = OrderedList::new(title, items, &add).empty(&empty);
    list = list.most(most).width(LIST).step(step);
    if !folders {
        list = list.editable();
    }
    let reply = list.show(ui);
    let mut after = items.to_vec();
    match reply.action {
        Some(ListAction::Add) if folders => page.picked.ask(ui.ctx(), setting.key, true),
        Some(ListAction::Add) => page.entry = Some((setting.key, None, String::new())),
        Some(ListAction::Edit(index)) => {
            let text = items.get(index).cloned().unwrap_or_default();
            page.entry = Some((setting.key, Some(index), text));
        }
        Some(ListAction::Remove(index)) if index < after.len() => {
            after.remove(index);
        }
        Some(ListAction::Move { from, to }) if from < after.len() => {
            let item = after.remove(from);
            after.insert(to.min(after.len()), item);
        }
        _ => {}
    }
    if let Some((key, place, mut typed)) = page.entry.take() {
        if key != setting.key {
            page.entry = Some((key, place, typed));
        } else {
            ui.add_space(space::S8);
            let id = Id::unique(("setting entry", setting.key));
            let is_new = !ui.memory(|memory| memory.has_focus(id));
            let name = t!("settings-list-new");
            let field = TextField::new(id, &name, &mut typed).without_label();
            let response = field.hint(&name).width(LIST).show(ui);
            if response.lost_focus() {
                let given_up = ui.input(|input| input.key_pressed(egui::Key::Escape));
                let typed = typed.trim();
                if !given_up && !typed.is_empty() {
                    match place.and_then(|place| after.get_mut(place)) {
                        Some(item) => typed.clone_into(item),
                        None => after.push(typed.to_owned()),
                    }
                }
            } else {
                if is_new {
                    response.request_focus();
                }
                page.entry = Some((key, place, typed));
            }
        }
    }
    if after != items {
        page.change(values, setting, SettingValue::List(after), true);
    }
    reply.response
}

/// Time and mode of the frame, for what moves inside a control.
pub(super) fn step(ui: &Ui, mode: MotionMode) -> Step {
    let dt = ui.input(|input| input.predicted_dt);
    Step { dt, mode }
}

fn reveal(path: &str) {
    let path = std::path::PathBuf::from(path);
    let shown = crate::startup::spawn("show folder", move || {
        if let Err(error) = fm_platform::open_with::reveal(&path, true) {
            tracing::warn!(%error, "cannot show the folder");
        }
    });
    if let Err(error) = shown {
        tracing::error!(%error, "cannot show the folder");
    }
}

/// Of a choice with a swatch: an accent, a canvas or `#rrggbb`.
fn color(name: &str, theme: &Theme) -> Color32 {
    let canvas = match name {
        "window" | "theme" => Canvas::Theme,
        "black" => Canvas::Black,
        "dark" => Canvas::Dark,
        "mid_grey" => Canvas::MidGrey,
        "light" => Canvas::Light,
        "white" | "" => Canvas::White,
        _ => {
            let written = || Color32::from_hex(name).ok();
            return named_accent(name)
                .or_else(written)
                .unwrap_or(theme.color.text);
        }
    };
    let [r, g, b] = canvas.color(theme);
    Color32::from_rgba_premultiplied(r, g, b, 255)
}

/// Shown numbers for each stored one.
fn scale(unit: Unit) -> f64 {
    if unit == Unit::Factor { 100.0 } else { 1.0 }
}

/// Without the noise of a number that had 32 bits.
fn plain(value: f64) -> f64 {
    (value * 1e4).round() / 1e4
}

fn unit_text(unit: Unit) -> String {
    match unit {
        Unit::None => String::new(),
        Unit::Factor | Unit::Percent => "%".into(),
        Unit::Times => "x".into(),
        Unit::Milliseconds => t!("settings-unit-ms"),
        Unit::Seconds => t!("settings-unit-s"),
        Unit::Minutes => t!("settings-unit-min"),
        Unit::Days => t!("settings-unit-days"),
        Unit::Megabytes => t!("settings-unit-mb"),
        Unit::Megapixels => t!("settings-unit-mp"),
        Unit::Pixels => t!("settings-unit-px"),
        Unit::PixelsPerSecond => t!("settings-unit-px-s"),
        Unit::Degrees => t!("settings-unit-degrees"),
    }
}

/// Values at the ends or in the middle that have a name, such as "Never" for 0.
fn words(setting: &Setting, scale: f64) -> Vec<(f64, String)> {
    let Kind::Number { least, most, .. } = setting.kind else {
        return Vec::new();
    };
    let named = [least, most].into_iter().filter_map(|value| {
        let word = text::lookup(&setting.choice_id(&value.to_string()), &[])?;
        Some((plain(value * scale), word))
    });
    named.collect()
}

fn number(setting: &Setting, value: f64) -> String {
    if let Some(word) = text::lookup(&setting.choice_id(&value.to_string()), &[]) {
        return word;
    }
    let unit = match setting.kind {
        Kind::Number { unit, .. } | Kind::Stops(_, unit) => unit,
        _ => Unit::None,
    };
    let shown = plain(value * scale(unit));
    match unit_text(unit) {
        unit if unit.is_empty() || unit == "%" || unit == "x" => format!("{shown}{unit}"),
        // Whole gigabytes are easier to read.
        _ if unit == Unit::Megabytes && shown >= 1024.0 && shown % 1024.0 == 0.0 => {
            format!("{} GB", shown / 1024.0)
        }
        unit => format!("{shown} {unit}"),
    }
}

/// The value as the user reads it.
pub(crate) fn value_text(setting: &Setting, value: &SettingValue) -> String {
    match (setting.kind, value) {
        (_, SettingValue::On(true)) => t!("settings-on"),
        (_, SettingValue::On(false)) => t!("settings-off"),
        (_, SettingValue::Number(value)) => number(setting, *value),
        (Kind::Choice(..) | Kind::Place { .. }, SettingValue::Text(name)) => {
            let title = text::lookup(&setting.choice_id(name), &[]);
            title.unwrap_or_else(|| name.clone())
        }
        (_, SettingValue::Text(text)) if text.is_empty() => {
            let usual = text::lookup(&setting.choice_id(""), &[]);
            usual.unwrap_or_else(|| t!("settings-nothing-set"))
        }
        (_, SettingValue::Text(text)) => text.clone(),
        (_, SettingValue::List(list)) if list.is_empty() => t!("settings-nothing-set"),
        (Kind::Ticks(_), SettingValue::List(list)) => {
            let names = list
                .iter()
                .map(|name| text::format(&setting.choice_id(name), &[]));
            names.collect::<Vec<_>>().join(", ")
        }
        (_, SettingValue::List(list)) => list.join(", "),
    }
}

#[cfg(test)]
mod tests {
    use fm_config::schema::find;

    use super::*;

    #[test]
    fn values_are_written_for_people() {
        let shown = |key: &str, value: SettingValue| value_text(find(key).unwrap(), &value);
        let number = SettingValue::Number;
        assert_eq!(
            shown("appearance.ui_scale", number(f64::from(1.1_f32))),
            "110%"
        );
        assert_eq!(shown("storage.thumbnails_mb", number(0.0)), "No limit");
        assert_eq!(shown("storage.thumbnails_mb", number(1024.0)), "1 GB");
        assert_eq!(shown("storage.thumbnails_mb", number(250.0)), "250 MB");
        assert_eq!(shown("browser.names", SettingValue::On(true)), "on");
        assert_eq!(
            shown("appearance.theme", SettingValue::Text("dark".into())),
            "Dark"
        );
    }
}
