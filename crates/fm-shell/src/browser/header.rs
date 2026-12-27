//! The strip above the grid: history, path, sort order and the window buttons.

use std::path::PathBuf;

use egui::{Align, Layout, Rect, Response, Role, Sense, Ui, UiBuilder, WidgetInfo, pos2, vec2};
use fm_core::SortKey;
use fm_platform::StripRect;
use fm_ui::text::fit_name;
use fm_ui::theme::{Icon, TextStyle, icon, size, space};
use fm_ui::widgets::{IconButton, Menu, MenuEntry};
use fm_ui::{t, text_id};

use super::{BrowserState, HEADER, Way};
use crate::commands::{Command, CommandId};
use crate::places;
use crate::screen::{ScreenCx, ScreenOut};
use crate::viewer::{strip_layout_of, window_buttons};

/// A folder of the path is not wider than this.
const CRUMB: f32 = 200.0;
/// Between two folders, for the caret.
const BETWEEN: f32 = 16.0;

/// The names of the sort keys and the word that a key file has for them.
pub const KEYS: [(SortKey, &str, fm_ui::TextId); 4] = [
    (SortKey::Name, "name", text_id!("browse-sort-name")),
    (
        SortKey::Modified,
        "modified",
        text_id!("browse-sort-modified"),
    ),
    (SortKey::Size, "size", text_id!("browse-sort-size")),
    (SortKey::Kind, "kind", text_id!("browse-sort-kind")),
];

fn command(name: &'static str, arg: &str) -> Command {
    Command {
        id: CommandId(name),
        arg: Some(arg.into()),
    }
}

pub(super) fn show(
    ui: &mut Ui,
    cx: &ScreenCx<'_>,
    browser: &BrowserState,
    width: f32,
    out: &mut ScreenOut,
) {
    out.strip = strip_layout_of(width * cx.scale, cx.scale, cx.ends, HEADER);
    let area = Rect::from_min_size(pos2(0.0, 0.0), vec2(width, HEADER));
    window_buttons(ui, cx, cx.theme, &out.strip);
    let [left, right] = cx.ends.insets.map(|inset| inset / cx.scale);
    let buttons = out.strip.buttons.iter();
    let taken = buttons.map(|(_, rect)| rect.width).sum::<f32>() / cx.scale;
    let mut inside = area;
    inside.min.x += left.max(space::S8);
    inside.max.x -= right + space::S8;
    if cx.ends.buttons_on_left {
        inside.min.x += taken;
    } else {
        inside.max.x -= taken;
    }
    let builder = UiBuilder::new()
        .max_rect(inside)
        .id_salt("header")
        .layout(Layout::left_to_right(Align::Center));
    ui.scope_builder(builder, |ui| {
        let mut used = Vec::new();
        let trail = browser.folder().map(places::trail).unwrap_or_default();
        for (enabled, icon, name) in [
            (
                true,
                icon::LIST,
                ("browse.sidebar", text_id!("cmd-browse-sidebar")),
            ),
            (
                browser.can_go(Way::Back),
                icon::ARROW_LEFT,
                ("browse.back", text_id!("cmd-browse-back")),
            ),
            (
                browser.can_go(Way::Forward),
                icon::ARROW_RIGHT,
                ("browse.forward", text_id!("cmd-browse-forward")),
            ),
            (
                trail.len() > 1,
                icon::ARROW_UP,
                ("browse.parent", text_id!("cmd-browse-parent")),
            ),
        ] {
            let response = button(ui, enabled, icon, &name.1.text());
            if response.clicked() {
                out.commands.push(Command::new(name.0));
            }
            used.push(response.rect);
        }
        let room = ui.available_rect_before_wrap();
        let menu = 2.0 * size::STRIP_BUTTON + 2.0 * space::S8;
        if !trail.is_empty() {
            let room = Rect::from_min_max(
                pos2(room.left() + space::S8, area.top()),
                pos2(room.right() - menu - space::S8, area.bottom()),
            );
            path(ui, cx, &trail, room, &mut used, out);
        }
        let at = pos2(inside.right() - menu, inside.top());
        let builder = UiBuilder::new()
            .max_rect(Rect::from_min_max(at, inside.max))
            .id_salt("view")
            .layout(Layout::right_to_left(Align::Center));
        ui.scope_builder(builder, |ui| {
            let name = t!("browse-view-menu");
            let enabled = browser.folder().is_some();
            let response = button(ui, enabled, icon::SLIDERS_HORIZONTAL, &name);
            used.push(response.rect);
            let entries = entries(browser);
            if let Some(chosen) = Menu::button(&response).name(&name).show(&entries) {
                out.commands.push(chosen.clone());
            }
            let name = t!("browse-open-menu");
            let response = button(ui, true, icon::FOLDER_OPEN, &name);
            used.push(response.rect);
            if let Some(chosen) = Menu::button(&response).name(&name).show(&open_entries()) {
                out.commands.push(chosen.clone());
            }
        });
        out.strip.interactive = used
            .into_iter()
            .map(|rect| strip_rect(rect, cx.scale))
            .collect();
    });
}

fn strip_rect(rect: Rect, scale: f32) -> StripRect {
    StripRect {
        x: rect.left() * scale,
        y: rect.top() * scale,
        width: rect.width() * scale,
        height: rect.height() * scale,
    }
}

fn button(ui: &mut Ui, enabled: bool, icon: Icon, name: &str) -> Response {
    ui.add_enabled(enabled, IconButton::new(icon, name).small())
}

/// What opens something from outside the folder on screen.
pub(crate) fn open_entries() -> Vec<MenuEntry<Command>> {
    vec![
        MenuEntry::item(Command::new("app.open"), t!("cmd-app-open")).key("Ctrl+O"),
        MenuEntry::item(Command::new("app.open_folder"), t!("cmd-app-open-folder")),
    ]
}

fn entries(browser: &BrowserState) -> Vec<MenuEntry<Command>> {
    let sort = &browser.view.sort;
    let mut entries: Vec<_> = KEYS
        .iter()
        .map(|(key, word, title)| {
            let entry = MenuEntry::item(command("browse.sort", word), title.text());
            entry.checked(sort.key == *key)
        })
        .collect();
    entries.extend([
        MenuEntry::Line,
        MenuEntry::item(
            Command::new("browse.descending"),
            t!("cmd-browse-descending"),
        )
        .checked(sort.descending),
        MenuEntry::item(
            Command::new("browse.hidden_files"),
            t!("cmd-browse-hidden-files"),
        )
        .checked(browser.view.hidden),
        MenuEntry::Line,
        MenuEntry::item(Command::new("browse.larger"), t!("cmd-browse-larger")).key("Ctrl++"),
        MenuEntry::item(Command::new("browse.smaller"), t!("cmd-browse-smaller")).key("Ctrl+-"),
        MenuEntry::Line,
        MenuEntry::item(Command::new("browse.sidebar"), t!("cmd-browse-sidebar"))
            .key("F9")
            .checked(if browser.is_narrow {
                browser.sidebar_over
            } else {
                places::sidebar().shown
            }),
    ]);
    entries
}

/// The folders from the disk or the server to the one on screen. Those that do not fit are in a menu.
fn path(
    ui: &mut Ui,
    cx: &ScreenCx<'_>,
    trail: &[(String, PathBuf)],
    room: Rect,
    used: &mut Vec<Rect>,
    out: &mut ScreenOut,
) {
    let names: Vec<_> = trail.iter().map(|(name, _)| name).collect();
    let mut shown = Vec::new();
    let mut wide = 0.0;
    for (up, name) in names.iter().enumerate() {
        let style = if up == 0 {
            TextStyle::BodyStrong
        } else {
            TextStyle::Body
        };
        let text = fit_name(ui.ctx(), name, style, CRUMB.min(room.width())).text;
        let line = style.line(&*text, egui::Color32::PLACEHOLDER, f32::INFINITY);
        let galley = ui.painter().layout_job(line);
        let width = galley.size().x + BETWEEN;
        let more = if up + 1 < names.len() {
            size::STRIP_BUTTON + BETWEEN
        } else {
            0.0
        };
        if up > 0 && wide + width + more > room.width() {
            break;
        }
        wide += width;
        shown.push((up, galley));
    }
    let color = &cx.theme.color;
    let mut x = room.left();
    let caret = |ui: &Ui, x: f32| {
        let at = pos2(x + BETWEEN / 2.0, room.center().y);
        icon::CARET_RIGHT.paint(ui.painter(), at, space::S12, color.text_muted);
    };
    if shown.len() < names.len() {
        let place =
            Rect::from_min_size(pos2(x, room.top()), vec2(size::STRIP_BUTTON, room.height()));
        let builder = UiBuilder::new()
            .max_rect(place)
            .id_salt("more folders")
            .layout(Layout::left_to_right(Align::Center));
        ui.scope_builder(builder, |ui| {
            let name = t!("browse-more-folders");
            let response = button(ui, true, icon::DOTS_THREE, &name);
            used.push(response.rect);
            let entries: Vec<_> = names
                .iter()
                .enumerate()
                .skip(shown.len())
                .map(|(up, name)| MenuEntry::item(up, name.as_str()))
                .collect();
            if let Some(up) = Menu::button(&response).name(&name).show(&entries) {
                out.commands.push(command("browse.parent", &up.to_string()));
            }
        });
        x += size::STRIP_BUTTON;
        caret(ui, x);
        x += BETWEEN;
    }
    for (up, galley) in shown.into_iter().rev() {
        let width = galley.size().x;
        let rect = Rect::from_min_size(pos2(x, room.top()), vec2(width, room.height()));
        let sense = if up == 0 {
            Sense::hover()
        } else {
            Sense::click()
        };
        let response = ui.interact(rect, ui.scope_id().with(("folder", up)), sense);
        let name = names.get(up).map_or("", |name| name.as_str());
        let role = if up == 0 { Role::Label } else { Role::Button };
        response.widget_info(|| WidgetInfo::labeled(role, true, name));
        let ink = if up == 0 || response.hovered() {
            color.text
        } else {
            color.text_secondary
        };
        let top = room.center().y - galley.size().y / 2.0;
        ui.painter()
            .galley_with_override_text_color(pos2(x, top), galley, ink);
        if up > 0 {
            used.push(rect);
            if response.clicked() {
                out.commands.push(command("browse.parent", &up.to_string()));
            }
        }
        x += width;
        if up > 0 {
            caret(ui, x);
            x += BETWEEN;
        }
    }
}
