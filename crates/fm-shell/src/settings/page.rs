//! How the page looks: a strip with the way back, the sections at the left, and at the right the
//! search and one column of rows. `docs/research/10-settings.md`, section 3.

use std::time::Duration;

use egui::text::{CCursor, CCursorRange, LayoutJob};
use egui::text_edit::TextEditState;
use egui::{
    Align, Area, Color32, Event, Id, Key, Layout, Modifiers, Order, Popup, Rect, Role, ScrollArea,
    Sense, Stroke, StrokeKind, Ui, UiBuilder, WidgetInfo, pos2, vec2,
};
use fm_config::SettingValue;
use fm_config::schema::{Applies, Kind, SECTIONS, Setting, Store};
use fm_motion::{MotionMode, Step};
use fm_platform::StripRect;
use fm_ui::theme::{ControlKind, TextStyle, icon, size, space};
use fm_ui::widgets::{
    Button, Dialog, DialogButton, IconButton, Menu, MenuEntry, Message, SearchField, Section,
    SectionList, Select,
};
use fm_ui::{t, text};

use super::search::Index;
use super::{
    ABOUT, CHANGED, RESTART, SettingsPage, Values, control, is_free, keys, storage, values,
};
use crate::commands::{Command, Request};
use crate::places;
use crate::screen::{ScreenCx, ScreenOut};
use crate::state::Mode;
use crate::viewer::{strip_layout_of, window_buttons};

const STRIP: f32 = 40.0;
const LIST: f32 = 200.0;
/// List and column together.
const WIDEST: f32 = 920.0;
/// A description goes on in a second line here.
const TEXT: f32 = 420.0;
/// Below this width of the window a menu stands for the list.
const NO_LIST: f32 = 760.0;
/// Below this one a control stands under its text.
const NARROW: f32 = 560.0;
/// Of the button that brings back the default. Every row keeps it free.
const RESET: f32 = size::STRIP_BUTTON;
/// The frame around a setting that a command has asked for.
const MARKED: Duration = Duration::from_secs(2);
const WEB: &str = "https://github.com/udaysinh-git/FastMedia";

/// What stands in the column.
enum Item {
    Section(usize),
    Group(&'static str),
    /// With the choice that a search has found.
    Row(&'static Setting, Option<String>),
}

#[derive(Clone, Copy, PartialEq)]
enum Act {
    Changed,
    Restart,
    File,
    ResetAll,
}

#[derive(Clone, Copy, PartialEq)]
enum RowAct {
    Reset,
    CopyName,
    CopyLine,
}

/// Everything that a row reads.
struct RowCx<'a, 'b> {
    cx: &'a ScreenCx<'b>,
    values: &'a Values,
    step: Step,
    /// The control stands under the text.
    is_narrow: bool,
}

fn search_id() -> Id {
    Id::unique("settings search")
}

/// Runs inside a pass of egui and fills the window.
pub(crate) fn draw(ui: &mut Ui, cx: &ScreenCx<'_>, page: &mut SettingsPage, out: &mut ScreenOut) {
    out.regions.canvas = Some(fm_gpu::Rect::new(0.0, 0.0, 0.0, 0.0));
    let ctx = ui.ctx().clone();
    let window = ctx.content_rect();
    // Before anything on the page has a chance to close.
    let had_popup = Popup::is_any_open(&ctx) || page.asks_reset || page.keys.is_busy();
    let focus = ctx.memory(|memory| memory.focused());
    let types_elsewhere = ctx.text_edit_focused() && focus != Some(search_id());
    Area::new(Id::unique("settings page"))
        .order(Order::Middle)
        .fixed_pos(window.min)
        .constrain(false)
        .fade_in(false)
        .show(&ctx, |ui| {
            ui.set_clip_rect(window);
            ui.allocate_rect(window, Sense::click());
            let color = &cx.theme.color;
            ui.painter().rect_filled(window, 0.0, color.window);
            let values = values(&cx.window.settings);
            take_picked(page, &values);
            take_keys(ui, page, had_popup, types_elsewhere);
            strip(ui, cx, window.width(), out);
            contents(ui, cx, page, &values, window);
        });
    if page.asks_reset {
        ask_reset(&ctx, cx, page);
    }
    keys::ask_key(&ctx, cx, page);
    if cx.window.mode == Mode::Browser {
        // A server can ask for a password at any time.
        places::show(ui, cx, None, out);
    }
    page.is_shown = true;
    let leaves = !had_popup
        && !types_elsewhere
        && page.entry.is_none()
        && ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape));
    if leaves {
        out.commands.push(Command::new("window.back"));
    }
}

/// Answers of the file dialog.
fn take_picked(page: &mut SettingsPage, values: &Values) {
    for (key, path) in page.picked.take() {
        let Some(setting) = fm_config::schema::find(key) else {
            continue;
        };
        let path = path.to_string_lossy().into_owned();
        let value = match values.get(key) {
            Some(SettingValue::List(list)) if list.contains(&path) => continue,
            Some(SettingValue::List(list)) => {
                SettingValue::List(list.iter().cloned().chain([path]).collect())
            }
            _ => SettingValue::Text(path),
        };
        page.change(values, setting, value, true);
    }
}

/// Undo, and letters that belong to the search although it does not have the focus.
fn take_keys(ui: &Ui, page: &mut SettingsPage, had_popup: bool, types_elsewhere: bool) {
    #[cfg(feature = "automation")]
    if let Some(typed) = page.script.typed.take() {
        page.search = typed;
    }
    if had_popup || types_elsewhere {
        return;
    }
    let ctx = ui.ctx();
    let in_search = ctx.memory(|memory| memory.has_focus(search_id()));
    // In a search with a text it takes back the typing.
    if !in_search || page.search.is_empty() {
        let undo = ui.input_mut(|input| input.consume_key(Modifiers::COMMAND, Key::Z));
        if undo && let Some(request) = page.take_back() {
            page.requests.push(request);
        }
    }
    let find = ui.input_mut(|input| input.consume_key(Modifiers::COMMAND, Key::F));
    let mut typed = String::new();
    if !in_search {
        ui.input_mut(|input| {
            input.events.retain(|event| match event {
                Event::Text(text) if !text.trim().is_empty() => {
                    typed.push_str(text);
                    false
                }
                _ => true,
            });
        });
    }
    if !page.is_shown && page.target.is_none() && !page.keys.is_wanted()
        || find
        || !typed.is_empty()
    {
        page.search.push_str(&typed);
        ctx.memory_mut(|memory| memory.request_focus(search_id()));
        let end = CCursorRange::one(CCursor::new(page.search.chars().count()));
        let mut state = TextEditState::load(ctx, search_id()).unwrap_or_default();
        state.cursor.set_char_range(Some(end));
        state.store(ctx, search_id());
    }
}

fn strip(ui: &mut Ui, cx: &ScreenCx<'_>, width: f32, out: &mut ScreenOut) {
    out.strip = strip_layout_of(width * cx.scale, cx.scale, cx.ends, STRIP);
    window_buttons(ui, cx, cx.theme, &out.strip);
    let left = (cx.ends.insets[0] / cx.scale).max(space::S8);
    let buttons = out.strip.buttons.iter().map(|(_, rect)| rect.width);
    let taken = if cx.ends.buttons_on_left {
        buttons.sum::<f32>() / cx.scale
    } else {
        0.0
    };
    let area = Rect::from_min_max(pos2(left + taken, 0.0), pos2(width, STRIP));
    let builder = UiBuilder::new()
        .max_rect(area)
        .id_salt("settings strip")
        .layout(Layout::left_to_right(Align::Center));
    let mut child = ui.new_child(builder);
    let back = child.add(IconButton::new(icon::ARROW_LEFT, &t!("settings-back")).small());
    if back.clicked() {
        out.commands.push(Command::new("window.back"));
    }
    out.strip.interactive.push(StripRect {
        x: back.rect.left() * cx.scale,
        y: back.rect.top() * cx.scale,
        width: back.rect.width() * cx.scale,
        height: back.rect.height() * cx.scale,
    });
    let at = pos2(back.rect.right() + space::S8, STRIP / 2.0);
    let title = t!("cmd-app-settings");
    let line = TextStyle::BodyStrong.line(&*title, cx.theme.color.text, f32::INFINITY);
    let galley = ui.painter().layout_job(line);
    let at = pos2(at.x, at.y - galley.size().y / 2.0);
    ui.painter().galley(at, galley, cx.theme.color.text);
}

fn contents(
    ui: &mut Ui,
    cx: &ScreenCx<'_>,
    page: &mut SettingsPage,
    values: &Values,
    window: Rect,
) {
    let items = items(page, values);
    let is_search = !page.search.trim().is_empty();
    let rows = |item: &Item| matches!(item, Item::Row(..));
    #[cfg(feature = "automation")]
    {
        page.script.rows = items.iter().filter(|item| rows(item)).count();
        page.script.controls.clear();
    }
    let mut hits = vec![0; SECTIONS.len()];
    let mut section = page.section;
    for item in &items {
        match item {
            Item::Section(at) => section = *at,
            item if rows(item) => {
                if let Some(hits) = hits.get_mut(section) {
                    *hits += 1;
                }
            }
            _ => {}
        }
    }
    let titles = titles();
    let has_list = window.width() >= NO_LIST;
    let whole = window.width().min(WIDEST);
    let left = ((window.width() - whole) / 2.0).round();
    let body = Rect::from_min_max(pos2(0.0, STRIP), window.max);
    let mut column = Rect::from_min_max(
        pos2(left + space::S24, body.top()),
        pos2(left + whole - space::S24, body.bottom()),
    );
    if has_list {
        let color = &cx.theme.color;
        let line = cx.theme.line_width();
        let panel = Rect::from_min_max(body.min, pos2(left + LIST, body.bottom()));
        ui.painter().rect_filled(panel, 0.0, color.panel);
        let stroke = Stroke::new(line, color.line);
        ui.painter()
            .vline(panel.right() - line / 2.0, panel.y_range(), stroke);
        column.min.x = panel.right() + space::S24;
        if left > 0.0 {
            column.max.x = left + whole;
        }
        let list = Rect::from_min_max(
            pos2(left + space::S8, body.top() + space::S12),
            pos2(left + LIST - space::S8, body.bottom() - space::S8),
        );
        let builder = UiBuilder::new().max_rect(list).id_salt("sections");
        ui.scope_builder(builder, |ui| {
            ScrollArea::vertical().show(ui, |ui| {
                let sections: Vec<_> = titles
                    .iter()
                    .enumerate()
                    .map(|(at, title)| match hits.get(at) {
                        Some(hits) if is_search => Section::new(title).hits(*hits),
                        None if is_search => Section::new(title).hits(0),
                        _ => Section::new(title),
                    })
                    .collect();
                let list =
                    SectionList::new(&t!("settings-sections"), &sections, page.section).show(ui);
                if let Some(section) = list.value {
                    go_to(page, section);
                }
            });
        });
    }
    let top = Rect::from_min_size(
        pos2(column.left(), column.top() + space::S12),
        vec2(column.width(), cx.theme.control_height()),
    );
    head(ui, page, &titles, top, has_list);
    let rest = Rect::from_min_max(pos2(column.left(), top.bottom() + space::S8), column.max);
    if items.is_empty() {
        nothing(ui, page, rest);
        return;
    }
    let row = RowCx {
        cx,
        values,
        step: control::step(ui, mode(cx)),
        is_narrow: window.width() < NARROW,
    };
    // The bar of the scroll area stands beside the rows.
    let wide = Rect::from_min_max(rest.min, pos2(rest.right() + space::S16, rest.bottom()));
    let builder = UiBuilder::new().max_rect(wide).id_salt("settings rows");
    ui.scope_builder(builder, |ui| {
        let place = if is_search { usize::MAX } else { page.section };
        let mut scroll = ScrollArea::vertical().id_salt(place).auto_shrink(false);
        if !page.is_shown && page.target.is_none() && !page.keys.is_wanted() {
            scroll = scroll.vertical_scroll_offset(0.0);
        }
        scroll.show(ui, |ui| {
            let start = ui.cursor().min;
            let mut y = start.y;
            for item in &items {
                let place = Rect::from_min_max(
                    pos2(start.x, y),
                    pos2(start.x + rest.width(), f32::INFINITY),
                );
                y = match item {
                    Item::Section(at) => section_title(ui, &row, page, *at, place, is_search),
                    Item::Group(group) => group_title(ui, &row, group, place),
                    Item::Row(setting, choice) => {
                        show_row(ui, &row, page, setting, choice.as_deref(), place)
                    }
                };
            }
            let name = SECTIONS.get(page.section).map(|section| section.name);
            if name == Some("input") && !is_search {
                y = keys::draw(ui, cx, page, start.x, y, rest.width());
            }
            if name == Some("storage") && !is_search {
                y = storage::draw(ui, cx, page, [start.x, y, rest.width()]);
            } else {
                page.is_counted = false;
            }
            if name == Some("servers") && !is_search {
                y = storage::trusted(ui, cx, [start.x, y, rest.width()]);
            }
            if page.section == ABOUT && !is_search {
                y = about(ui, &row, page, start.x, y, rest.width());
            }
            let used = Rect::from_min_max(start, pos2(start.x + rest.width(), y + space::S24));
            ui.allocate_rect(used, Sense::hover());
        });
    });
}

fn mode(cx: &ScreenCx<'_>) -> MotionMode {
    super::motion(&cx.window.settings)
}

fn titles() -> Vec<String> {
    let sections = SECTIONS.iter();
    let titles = sections.map(|section| text::format(&section_id(section.name), &[]));
    titles.chain([t!("settings-about")]).collect()
}

fn section_id(name: &str) -> String {
    format!("set-section-{name}")
}

fn go_to(page: &mut SettingsPage, section: usize) {
    page.section = section;
    page.search.clear();
    page.target = None;
    page.entry = None;
}

/// The rows of the open section, or what the search has found below the titles of its sections.
fn items(page: &mut SettingsPage, values: &Values) -> Vec<Item> {
    let mut items = Vec::new();
    let typed = page.search.trim();
    if typed.is_empty() {
        let Some(section) = SECTIONS.get(page.section) else {
            return vec![Item::Section(ABOUT)];
        };
        items.push(Item::Section(page.section));
        for setting in section.settings {
            items.extend(setting.group.map(Item::Group));
            items.push(Item::Row(setting, None));
        }
        return items;
    }
    let is_changed = |setting: &Setting| is_changed(values, setting);
    let found: Vec<_> = if let CHANGED | RESTART = typed {
        let only_restart = typed == RESTART;
        let sections = SECTIONS.iter().enumerate();
        let all = sections.flat_map(|(at, section)| section.settings.iter().map(move |s| (at, s)));
        let all = all.filter(|(_, setting)| {
            is_changed(setting) && (!only_restart || setting.applies == Applies::Restart)
        });
        all.map(|(section, setting)| (section, setting, None))
            .collect()
    } else {
        let hits = page.index.get_or_insert_with(Index::new).find(typed);
        let hits = hits.into_iter();
        hits.map(|hit| (hit.section, hit.setting, hit.choice))
            .collect()
    };
    let mut last = None;
    for (section, setting, choice) in found {
        if last != Some(section) {
            items.push(Item::Section(section));
            last = Some(section);
        }
        items.push(Item::Row(setting, choice));
    }
    items
}

fn is_changed(values: &Values, setting: &Setting) -> bool {
    let value = values.get(setting.key);
    value.is_some_and(|value| *value != setting.default.value())
}

/// The search and the menu beside it.
fn head(ui: &mut Ui, page: &mut SettingsPage, titles: &[String], place: Rect, has_list: bool) {
    let mut left = place.left();
    if !has_list {
        let width = (place.width() * 0.4).min(LIST);
        let at = Rect::from_min_size(place.min, vec2(width, place.height()));
        let mut child = ui.new_child(UiBuilder::new().max_rect(at).id_salt("section"));
        let titles: Vec<&str> = titles.iter().map(String::as_str).collect();
        let name = t!("settings-sections");
        let select = Select::new(&name, &titles, page.section).without_label();
        if let Some(section) = select.width(width).show(&mut child) {
            go_to(page, section);
        }
        left = at.right() + space::S8;
    }
    let right = place.right() - size::STRIP_BUTTON - space::S8;
    let at = Rect::from_min_max(pos2(left, place.top()), pos2(right, place.bottom()));
    let mut child = ui.new_child(UiBuilder::new().max_rect(at).id_salt("search"));
    let name = t!("settings-search");
    SearchField::new(search_id(), &name, &mut page.search).show(&mut child);

    let at = Rect::from_min_max(pos2(right + space::S8, place.top()), place.max);
    let builder = UiBuilder::new()
        .max_rect(at)
        .id_salt("menu")
        .layout(Layout::left_to_right(Align::Center));
    let mut child = ui.new_child(builder);
    let name = t!("settings-menu");
    let button = child.add(IconButton::new(icon::DOTS_THREE, &name).small());
    let entries = [
        MenuEntry::item(Act::Changed, t!("settings-show-changed")),
        MenuEntry::item(Act::Restart, t!("settings-show-restart")),
        MenuEntry::Line,
        MenuEntry::item(Act::File, t!("settings-open-file")),
        MenuEntry::Line,
        MenuEntry::item(Act::ResetAll, t!("settings-reset-all")),
    ];
    match Menu::button(&button).name(&name).show(&entries) {
        Some(Act::Changed) => page.search = CHANGED.into(),
        Some(Act::Restart) => page.search = RESTART.into(),
        Some(Act::File) => page.requests.push(Request::ShowSettingsFile),
        Some(Act::ResetAll) => page.asks_reset = true,
        None => {}
    }
}

fn nothing(ui: &mut Ui, page: &mut SettingsPage, place: Rect) {
    let typed = page.search.trim();
    let message = Message {
        icon: Some(icon::MAGNIFYING_GLASS),
        title: match typed {
            CHANGED => t!("settings-nothing-changed"),
            RESTART => t!("settings-nothing-waits"),
            typed => t!("settings-nothing", text = typed),
        },
        actions: vec![t!("settings-clear")],
        ..Message::default()
    };
    let builder = UiBuilder::new().max_rect(place).id_salt("nothing");
    let pressed = ui.scope_builder(builder, |ui| message.show(ui)).inner;
    if pressed.is_some() {
        page.search.clear();
        ui.memory_mut(|memory| memory.request_focus(search_id()));
    }
}

/// Returns where the next item begins, like the other parts of the column.
fn section_title(
    ui: &mut Ui,
    row: &RowCx<'_, '_>,
    page: &mut SettingsPage,
    at: usize,
    place: Rect,
    is_search: bool,
) -> f32 {
    let title = titles().into_iter().nth(at).unwrap_or_default();
    let color = row.cx.theme.color.text;
    let above = if is_search { space::S16 } else { space::S8 };
    let height = size::CONTROL;
    let middle = place.top() + above + height / 2.0;
    let galley = ui
        .painter()
        .layout_job(TextStyle::Title.line(&*title, color, place.width()));
    let area = Rect::from_min_size(
        pos2(place.left(), middle - galley.size().y / 2.0),
        galley.size(),
    );
    ui.painter().galley(area.min, galley, color);
    let id = ui.scope_id().with(("title", at));
    let heading = ui.interact(area, id, Sense::hover());
    heading.widget_info(|| WidgetInfo::labeled(Role::Heading, true, &title));
    let settings = SECTIONS.get(at).map_or(&[][..], |section| section.settings);
    let changed: Vec<_> = settings
        .iter()
        .filter(|setting| is_free(setting) && is_changed(row.values, setting))
        .collect();
    if !changed.is_empty() && !is_search {
        let area = Rect::from_min_max(
            pos2(place.center().x, middle - height / 2.0),
            pos2(place.right(), middle + height / 2.0),
        );
        let builder = UiBuilder::new()
            .max_rect(area)
            .id_salt(("reset section", at))
            .layout(Layout::right_to_left(Align::Center));
        let mut child = ui.new_child(builder);
        let name = t!("settings-reset-section");
        let button = Button::new(&name).kind(ControlKind::Quiet);
        if child.add(button).clicked() {
            page.reset(row.values, &changed, &title);
        }
    }
    place.top() + above + height + space::S8
}

fn group_title(ui: &mut Ui, row: &RowCx<'_, '_>, group: &str, place: Rect) -> f32 {
    let title = text::format(&format!("set-group-{group}"), &[]);
    let color = row.cx.theme.color.text;
    let line = TextStyle::BodyStrong.line(&*title, color, place.width());
    let galley = ui.painter().layout_job(line);
    let area = Rect::from_min_size(pos2(place.left(), place.top() + space::S16), galley.size());
    ui.painter().galley(area.min, galley, color);
    let id = ui.scope_id().with(("group", group));
    let heading = ui.interact(area, id, Sense::hover());
    heading.widget_info(|| WidgetInfo::labeled(Role::Heading, true, &title));
    area.bottom() + space::S8
}

/// The line below the title: what the setting does, then in weaker ink what the user has to know.
fn about_text(
    row: &RowCx<'_, '_>,
    setting: &Setting,
    choice: Option<&str>,
    width: f32,
) -> LayoutJob {
    let color = &row.cx.theme.color;
    let about = text::lookup(&format!("{}-about", setting.text_id()), &[]).unwrap_or_default();
    let mut notes = Vec::new();
    if let Some(choice) = choice {
        notes.push(t!("settings-contains", choice = choice));
    }
    if let Some(other) = missing(row.values, setting) {
        let name = text::format(&other.text_id(), &[]);
        notes.push(t!("settings-needs", name = name));
    }
    if !setting.wired {
        notes.push(t!("settings-unused"));
    }
    match setting.applies {
        Applies::Now => {}
        Applies::Restart => notes.push(t!("settings-restart")),
        Applies::NextFile => notes.push(t!("settings-next-file")),
        Applies::NewThumbnails => notes.push(t!("settings-new-thumbnails")),
        Applies::NewConnection => notes.push(t!("settings-new-connection")),
    }
    let mut job = TextStyle::Small.lines(&*about, color.text_secondary, width);
    let notes = notes.join(" ");
    if !notes.is_empty() {
        let gap = if about.is_empty() { "" } else { " " };
        let weak = TextStyle::Small.lines(notes, color.text_muted, width);
        if let Some(section) = weak.sections.first() {
            job.append(gap, 0.0, section.format.clone());
            job.append(&weak.text, 0.0, section.format.clone());
        }
    }
    job
}

/// The setting that has to be on for this one, while it is off.
fn missing(values: &Values, setting: &Setting) -> Option<&'static Setting> {
    let other = fm_config::schema::find(setting.needs?)?;
    let is_off = match values.get(other.key)? {
        SettingValue::On(on) => !on,
        SettingValue::Text(name) => ["off", "none", "never"].contains(&&**name),
        _ => false,
    };
    is_off.then_some(other)
}

fn show_row(
    ui: &mut Ui,
    row: &RowCx<'_, '_>,
    page: &mut SettingsPage,
    setting: &'static Setting,
    choice: Option<&str>,
    place: Rect,
) -> f32 {
    let theme = row.cx.theme;
    let color = &theme.color;
    let title = text::format(&setting.text_id(), &[]);
    let free = is_free(setting) && missing(row.values, setting).is_none();
    let line = theme.line_width();
    ui.painter().hline(
        place.x_range(),
        place.top() + line / 2.0,
        Stroke::new(line, color.line),
    );
    let first = TextStyle::Body.line_height();
    let text_top = place.top() + space::S12;
    let middle = text_top + first / 2.0;

    ui.push_id(setting.key, |ui| {
        // The text is drawn after the control, whose width it has to respect. Under a narrow text
        // the control has to wait.
        let full = if row.is_narrow {
            place.width()
        } else {
            place.width() - space::S8
        };
        let mut below = None;
        if row.is_narrow {
            let text = write(
                ui,
                row,
                setting,
                choice,
                &title,
                pos2(place.left(), text_top),
                full,
            );
            below = Some(text);
        }
        let height = theme.control_height();
        let top = match below {
            Some(text) => text.bottom() + space::S8,
            None => middle - height / 2.0,
        };
        // Only a list is higher than its line.
        let align = match setting.kind {
            Kind::List { .. } => Align::Min,
            _ => Align::Center,
        };
        let layout = if row.is_narrow {
            Layout::left_to_right(align)
        } else {
            Layout::right_to_left(align)
        };
        let room = if row.is_narrow {
            place.left()..=place.right() - RESET - space::S8
        } else {
            place.center().x - space::S48..=place.right()
        };
        let area = Rect::from_x_y_ranges(room, top..=top + height);
        let builder = UiBuilder::new().max_rect(area).layout(layout);
        let mut child = ui.new_child(builder);
        if !free {
            child.disable();
        }
        let focus = control::show(&mut child, page, row.values, setting, row.step);
        let used = child.min_rect();
        #[cfg(feature = "automation")]
        {
            let at = focus
                .as_ref()
                .map_or(used.center(), |shown| shown.rect.center());
            if ui.clip_rect().contains(at) {
                let at = [at.x * row.cx.scale, at.y * row.cx.scale];
                page.script.controls.insert(setting.key, at);
            }
        }

        let reset = if row.is_narrow {
            place.right() - RESET
        } else {
            used.left() - space::S8 - RESET
        };
        if free && is_changed(row.values, setting) {
            let default = control::value_text(setting, &setting.default.value());
            let name = t!("settings-back-to", value = default);
            let center = pos2(reset + RESET / 2.0, top + height / 2.0);
            let area = Rect::from_center_size(center, vec2(RESET, RESET));
            let builder = UiBuilder::new().max_rect(area).id_salt("reset");
            let mut child = ui.new_child(builder);
            let button = IconButton::new(icon::ARROW_COUNTER_CLOCKWISE, &name).small();
            if child.add(button).clicked() {
                page.drafts.remove(setting.key);
                page.change(row.values, setting, setting.default.value(), true);
            }
        }

        let text = below.unwrap_or_else(|| {
            let width = (reset - space::S8 - place.left()).clamp(1.0, TEXT);
            write(
                ui,
                row,
                setting,
                choice,
                &title,
                pos2(place.left(), text_top),
                width,
            )
        });
        let least = place.top() + theme.size(44.0);
        let under = if row.is_narrow {
            space::S12
        } else {
            space::S4 + line
        };
        let bottom = (text.bottom() + space::S12)
            .max(used.bottom() + under)
            .max(least)
            .round();
        let whole = Rect::from_min_max(place.min, pos2(place.right(), bottom));

        // The text belongs to its control, as a label does.
        let target = Rect::from_min_max(text.min, pos2(text.right(), text.bottom()));
        let label = ui.interact(target, ui.scope_id().with("text"), Sense::CLICK);
        label.widget_info(|| WidgetInfo::labeled(Role::Label, true, &title));
        if label.clicked()
            && free
            && let Some(control) = &focus
        {
            control.request_focus();
            if let (Kind::Toggle, Some(SettingValue::On(on))) =
                (setting.kind, row.values.get(setting.key))
            {
                page.change(row.values, setting, SettingValue::On(!on), true);
            }
        }
        menu(&label, row, page, setting, free);
        if focus.as_ref().is_some_and(egui::Response::gained_focus) {
            ui.scroll_to_rect(whole.expand(space::S8), None);
        }
        mark(ui, row.cx, page, setting, whole, focus.as_ref());
        bottom
    })
    .inner
}

/// Title and description. Returns their place.
fn write(
    ui: &Ui,
    row: &RowCx<'_, '_>,
    setting: &Setting,
    choice: Option<&str>,
    title: &str,
    at: egui::Pos2,
    width: f32,
) -> Rect {
    let ink = row.cx.theme.color.text;
    let painter = ui.painter();
    let galley = painter.layout_job(TextStyle::Body.lines(title, ink, width));
    let mut area = Rect::from_min_size(at, galley.size());
    painter.galley(at, galley, ink);
    let about = about_text(row, setting, choice, width);
    if !about.text.is_empty() {
        let galley = painter.layout_job(about);
        let at = area.left_bottom();
        area = area.union(Rect::from_min_size(at, galley.size()));
        painter.galley(at, galley, Color32::PLACEHOLDER);
    }
    area
}

fn menu(
    label: &egui::Response,
    row: &RowCx<'_, '_>,
    page: &mut SettingsPage,
    setting: &'static Setting,
    free: bool,
) {
    let mut entries = vec![
        MenuEntry::item(RowAct::CopyName, t!("settings-copy-name")),
        MenuEntry::item(RowAct::CopyLine, t!("settings-copy-line")),
    ];
    if free && is_changed(row.values, setting) {
        entries.insert(0, MenuEntry::item(RowAct::Reset, t!("settings-reset-one")));
    }
    let text = match Menu::context(label).show(&entries) {
        Some(RowAct::Reset) => {
            page.change(row.values, setting, setting.default.value(), true);
            return;
        }
        Some(RowAct::CopyName) => setting.key.to_owned(),
        Some(RowAct::CopyLine) => match row.values.get(setting.key) {
            Some(value) => format!("{} = {value}", setting.key),
            None => return,
        },
        None => return,
    };
    page.requests.push(Request::CopyText(text));
}

/// Leads the eye to the setting that a command has asked for.
fn mark(
    ui: &Ui,
    cx: &ScreenCx<'_>,
    page: &mut SettingsPage,
    setting: &Setting,
    whole: Rect,
    control: Option<&egui::Response>,
) {
    let Some((key, since)) = page.target.filter(|(key, _)| *key == setting.key) else {
        return;
    };
    let since = since.unwrap_or_else(|| {
        ui.scroll_to_rect(whole, Some(Align::Center));
        if let Some(control) = control {
            control.request_focus();
        }
        cx.now
    });
    let shown = cx.now.saturating_duration_since(since);
    if shown >= MARKED {
        page.target = None;
        return;
    }
    page.target = Some((key, Some(since)));
    let stroke = Stroke::new(cx.theme.line_width(), cx.theme.color.line_strong);
    let frame = whole.expand2(vec2(space::S8, 0.0));
    ui.painter()
        .rect_stroke(frame, 0.0, stroke, StrokeKind::Inside);
    ui.ctx().request_repaint_after(MARKED - shown);
}

/// Rows without a setting.
fn about(
    ui: &mut Ui,
    row: &RowCx<'_, '_>,
    page: &mut SettingsPage,
    left: f32,
    top: f32,
    width: f32,
) -> f32 {
    let theme = row.cx.theme;
    let color = &theme.color;
    let mut y = top;
    let copy = t!("settings-copy");
    for (title, value) in [
        (t!("settings-version"), env!("CARGO_PKG_VERSION")),
        (t!("settings-web"), WEB),
    ] {
        let height = theme.size(60.0);
        let line = theme.line_width();
        let stroke = Stroke::new(line, color.line);
        ui.painter()
            .hline(left..=left + width, y + line / 2.0, stroke);
        let first = TextStyle::Body.line(&*title, color.text, width);
        let first = ui.painter().layout_job(first);
        let second = TextStyle::Small.line(value, color.text_secondary, width - TEXT / 2.0);
        let second = ui.painter().layout_job(second);
        let at = pos2(left, y + space::S12);
        let under = pos2(left, at.y + first.size().y);
        ui.painter().galley(at, first, color.text);
        ui.painter().galley(under, second, color.text_secondary);
        let area = Rect::from_min_size(pos2(left, y), vec2(width, height));
        let builder = UiBuilder::new()
            .max_rect(area)
            .id_salt(value)
            .layout(Layout::right_to_left(Align::Center));
        let mut child = ui.new_child(builder);
        if child.add(Button::new(&copy)).clicked() {
            page.requests.push(Request::CopyText(value.to_owned()));
        }
        y += height;
    }
    y
}

fn ask_reset(ctx: &egui::Context, cx: &ScreenCx<'_>, page: &mut SettingsPage) {
    let (reset, cancel) = (t!("settings-reset-do"), t!("settings-cancel"));
    let buttons = [
        DialogButton::new(&cancel, ControlKind::Plain),
        DialogButton::new(&reset, ControlKind::Primary),
    ];
    let title = t!("settings-reset-all-ask");
    let dialog = Dialog::new(Id::unique("reset settings"), &title, &buttons, 0);
    let pressed = dialog.show(ctx, |ui| {
        ui.add(fm_ui::widgets::Text::new(t!("settings-reset-all-about")).wrap());
    });
    if pressed == Some(1) {
        let all: Vec<_> = fm_config::schema::all()
            .filter(|setting| is_free(setting) && setting.store != Store::Keys)
            .collect();
        let values = values(&cx.window.settings);
        page.reset(&values, &all, &t!("settings-all"));
    }
    if pressed.is_some() {
        page.asks_reset = false;
    }
}
