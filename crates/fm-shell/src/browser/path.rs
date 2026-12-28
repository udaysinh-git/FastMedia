//! The path in the header: a row of folders, or a field to type in.

use std::path::PathBuf;

use egui::{Align, Layout, Rect, Role, Sense, Ui, UiBuilder, WidgetInfo, pos2, vec2};
use fm_ui::t;
use fm_ui::text::fit_name;
use fm_ui::theme::{TextStyle, icon, size, space};
use fm_ui::widgets::{Menu, MenuEntry};

use super::BrowserState;
use super::header::{button, command};
use crate::screen::{ScreenCx, ScreenOut};

/// A folder is not wider than this.
const CRUMB: f32 = 200.0;
/// Between two folders, for the caret.
const BETWEEN: f32 = 16.0;

#[derive(Default)]
pub(crate) struct State {}

/// Esc.
pub(super) fn dismiss(_browser: &mut BrowserState) -> bool {
    false
}

/// `trail` begins with the open folder. What goes into `used` takes clicks, the rest of the header
/// moves the window.
///
/// The folders from the disk or the server to the one on screen. Those that do not fit are in a menu.
pub(super) fn show(
    ui: &mut Ui,
    cx: &ScreenCx<'_>,
    _browser: &mut BrowserState,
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
