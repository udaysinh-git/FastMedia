//! The strip above the grid: history, path, sort order and the window buttons.

use egui::{Align, Layout, Rect, Response, Sense, Stroke, Ui, UiBuilder, WidgetInfo, pos2, vec2};
use fm_core::SortKey;
use fm_platform::StripRect;
use fm_ui::grid::EDGES;
use fm_ui::theme::{Icon, icon, size, space};
use fm_ui::widgets::{IconButton, Menu, MenuEntry};
use fm_ui::{t, text_id};

use super::{BrowserState, HEADER, Way, cell, path};
use crate::commands::{Command, CommandId};
use crate::places;
use crate::screen::{ScreenCx, ScreenOut};
use crate::viewer::{strip_layout_of, window_buttons};

/// Of the slider for the size of the cells.
const SLIDER: f32 = 96.0;
const KNOB: f32 = 5.0;
/// A header that is narrower keeps its room for the path.
const NARROW: f32 = 640.0;

/// The names of the sort keys and the word that a key file has for them.
pub const KEYS: [(SortKey, &str, fm_ui::TextId); 5] = [
    (SortKey::Name, "name", text_id!("browse-sort-name")),
    (
        SortKey::Modified,
        "modified",
        text_id!("browse-sort-modified"),
    ),
    (SortKey::Size, "size", text_id!("browse-sort-size")),
    (SortKey::Kind, "kind", text_id!("browse-sort-kind")),
    (
        SortKey::Dimensions,
        "dimensions",
        text_id!("browse-sort-dimensions"),
    ),
];

pub(super) fn command(name: &'static str, arg: &str) -> Command {
    Command {
        id: CommandId(name),
        arg: Some(arg.into()),
    }
}

pub(super) fn show(
    ui: &mut Ui,
    cx: &ScreenCx<'_>,
    browser: &mut BrowserState,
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
        let has_slider = browser.folder().is_some() && inside.width() >= NARROW;
        let slider = if has_slider { SLIDER + space::S16 } else { 0.0 };
        let menu = 2.0 * size::STRIP_BUTTON + 2.0 * space::S8 + slider;
        if !trail.is_empty() {
            let room = Rect::from_min_max(
                pos2(room.left() + space::S8, area.top()),
                pos2(room.right() - menu - space::S8, area.bottom()),
            );
            path::show(ui, cx, browser, &trail, room, &mut used, out);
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
            if has_slider {
                ui.add_space(space::S8);
                used.push(sizes(ui, cx, browser, out));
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

pub(super) fn button(ui: &mut Ui, enabled: bool, icon: Icon, name: &str) -> Response {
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
            Command::new("browse.folders_first"),
            t!("cmd-browse-folders-first"),
        )
        .checked(sort.folders_first),
        MenuEntry::item(
            Command::new("browse.hidden_files"),
            t!("cmd-browse-hidden-files"),
        )
        .checked(browser.view.hidden),
        MenuEntry::Line,
        MenuEntry::item(Command::new("browse.larger"), t!("cmd-browse-larger")).key("Ctrl++"),
        MenuEntry::item(Command::new("browse.smaller"), t!("cmd-browse-smaller")).key("Ctrl+-"),
        MenuEntry::Line,
        MenuEntry::item(command("browse.cell", cell::WHOLE), t!("cell-shape-whole"))
            .checked(!cell::is_square()),
        MenuEntry::item(
            command("browse.cell", cell::SQUARE),
            t!("cell-shape-square"),
        )
        .checked(cell::is_square()),
        MenuEntry::Line,
        MenuEntry::item(Command::new("browse.sidebar"), t!("cmd-browse-sidebar"))
            .key("F9")
            .checked(if browser.is_narrow {
                browser.sidebar_over
            } else {
                places::sidebar().shown
            }),
        MenuEntry::Line,
        MenuEntry::item(Command::new("app.settings"), t!("cmd-app-settings")).key("Ctrl+,"),
    ]);
    entries
}

/// The six sizes of the cells on a line.
fn sizes(ui: &mut Ui, cx: &ScreenCx<'_>, browser: &BrowserState, out: &mut ScreenOut) -> Rect {
    // Not a stop for Tab: the keys for the sizes work everywhere in the browser.
    let sense = Sense::CLICK | Sense::DRAG;
    let (rect, response) = ui.allocate_exact_size(vec2(SLIDER, size::STRIP_BUTTON), sense);
    let edge = browser.edge();
    let name = t!("browse-cell-size");
    response.widget_info(|| WidgetInfo::slider(true, f64::from(edge), &name));
    let line = rect.shrink2(vec2(KNOB, 0.0));
    let last = (EDGES.len() - 1) as f32;
    let current = EDGES.iter().position(|known| *known == edge).unwrap_or(0);
    let pressed = response.is_pointer_button_down_on() || response.clicked();
    if let Some(at) = response.interact_pointer_pos().filter(|_| pressed) {
        let part = ((at.x - line.left()) / line.width()).clamp(0.0, 1.0);
        let wanted = (part * last).round() as usize;
        if wanted != current
            && let Some(edge) = EDGES.get(wanted)
        {
            out.commands.push(command("browse.size", &edge.to_string()));
        }
    }
    let color = &cx.theme.color;
    let ink = if pressed || response.hovered() {
        color.text
    } else {
        color.text_secondary
    };
    let track = Stroke::new(space::S2, color.line_strong);
    ui.painter().hline(line.x_range(), line.center().y, track);
    let x = line.left() + current as f32 / last * line.width();
    ui.painter()
        .circle_filled(pos2(x, line.center().y), KNOB, ink);
    rect
}
