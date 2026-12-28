//! The title strip over the picture: folder, name, counter, size, zoom and the window buttons.

use egui::{
    Align2, Color32, Context, Id, Order, Popup, Rect, Role, Sense, Ui, WidgetInfo, pos2, vec2,
};
use fm_platform::{StripButton, StripLayout, StripRect};
use fm_ui::text::fit_name;
use fm_ui::theme::{Icon, TextStyle, Theme, ThemeKind, icon, size, space};
use fm_ui::widgets::{Menu, MenuEntry, tooltip};
use fm_ui::{TextId, t, text_id};

use super::{Facts, is_light, moves};
use crate::browser::header::open_entries;
use crate::commands::Command;
use crate::screen::{ScreenCx, ScreenOut, StripEnds};

/// Points.
const HEIGHT: f32 = 32.0;
const BUTTON: f32 = 46.0;
/// Between two texts.
const GAP: f32 = space::S16;
/// The name keeps at least this much. Other texts go first.
const NAME: f32 = 160.0;

/// What the strip can say about a file, by the names in the settings.
pub(super) const ITEMS: [&str; 4] = ["folder", "position", "pixels", "zoom"];

/// In physical pixels.
pub fn height(scale: f32) -> f32 {
    (HEIGHT * scale).round()
}

/// The strip for the hit test of the system, in a window that is `width` physical pixels wide.
/// Needs no pass of egui, so the window can be moved and closed from the first frame on.
pub(crate) fn strip_layout(width: f32, scale: f32, ends: StripEnds) -> StripLayout {
    strip_layout_of(width, scale, ends, HEIGHT)
}

/// The same for a strip of another height in points.
pub(crate) fn strip_layout_of(width: f32, scale: f32, ends: StripEnds, height: f32) -> StripLayout {
    let [left, right] = ends.insets;
    let height = (height * scale).round();
    let button = (BUTTON * scale).round();
    let mut buttons = Vec::new();
    if !ends.system_buttons {
        let order = [
            StripButton::Close,
            StripButton::Maximize,
            StripButton::Minimize,
        ];
        for (place, kind) in (0..).zip(order) {
            let from_end = button * place as f32;
            let rect = StripRect {
                x: if ends.buttons_on_left {
                    left + from_end
                } else {
                    width - right - button - from_end
                },
                y: 0.0,
                width: button,
                height,
            };
            buttons.push((kind, rect));
        }
    }
    StripLayout {
        height,
        buttons,
        interactive: Vec::new(),
    }
}

/// The colours for text that lies on the canvas itself, whatever the theme is.
pub fn theme_on(canvas: [u8; 3], theme: &Theme) -> Theme {
    if theme.kind == ThemeKind::HighContrast {
        return theme.clone();
    }
    Theme::new(if is_light(canvas) {
        ThemeKind::Light
    } else {
        ThemeKind::Dark
    })
}

pub fn show(ctx: &Context, cx: &ScreenCx<'_>, facts: &Facts, out: &mut ScreenOut) {
    let (options, look) = (&cx.window.viewer.options, &cx.window.viewer.look);
    if !options.strip && !look.strip_over {
        return;
    }
    let width = ctx.content_rect().width();
    let canvas = options.canvas.color(cx.theme);
    let theme = theme_on(canvas, cx.theme);
    let area = Rect::from_min_size(pos2(0.0, 0.0), vec2(width, height(cx.scale) / cx.scale));
    egui::Area::new(Id::unique("title strip"))
        .order(Order::Middle)
        .fixed_pos(area.min)
        .constrain(false)
        .fade_in(false)
        .show(ctx, |ui| {
            ui.set_clip_rect(area);
            ui.allocate_rect(area, Sense::hover());
            let [r, g, b] = canvas;
            let fill = Color32::from_rgba_premultiplied(r, g, b, 255);
            ui.painter().rect_filled(area, 0.0, fill);
            contents(ui, cx, &theme, area, facts, out);
        });
}

/// Texts and buttons without the ground they stand on.
pub(super) fn contents(
    ui: &Ui,
    cx: &ScreenCx<'_>,
    theme: &Theme,
    area: Rect,
    facts: &Facts,
    out: &mut ScreenOut,
) {
    out.strip = strip_layout(area.width() * cx.scale, cx.scale, cx.ends);
    let [left, right] = cx.ends.insets.map(|inset| inset / cx.scale);
    let mut inside = area;
    inside.min.x += left.max(space::S12);
    inside.max.x -= right + space::S12;
    let taken = out
        .strip
        .buttons
        .iter()
        .map(|(_, rect)| rect.width)
        .sum::<f32>()
        / cx.scale;
    if cx.ends.buttons_on_left {
        inside.min.x += taken;
    } else {
        inside.max.x -= taken;
    }
    if !cx.window.viewer.look.calm {
        window_buttons(ui, cx, theme, &out.strip);
    }
    // They keep their room when the pointer rests, so that the texts stay where they are.
    let [mut first, mut last] = [inside; 2];
    first.max.x = first.min.x + size::STRIP_BUTTON;
    last.min.x = last.max.x - size::STRIP_BUTTON;
    inside.min.x = first.max.x + space::S8;
    inside.max.x = last.min.x - space::S8;
    if !cx.window.viewer.look.calm || Popup::is_any_open(ui.ctx()) {
        ways_out(ui, cx, theme, [first, last], out);
    }
    texts(ui, cx, theme, facts, inside, area.center().x, out);
}

/// The button that leads to the folder, and the menu with everything else that has no button.
fn ways_out(
    ui: &Ui,
    cx: &ScreenCx<'_>,
    theme: &Theme,
    [first, last]: [Rect; 2],
    out: &mut ScreenOut,
) {
    let button = |rect: Rect, icon: Icon, name: &str| {
        let response = ui.interact(rect, ui.scope_id().with(("way out", name)), Sense::click());
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
        let color = &theme.color;
        let ink = if response.hovered() {
            color.text
        } else {
            color.text_secondary
        };
        icon.paint(ui.painter(), rect.center(), size::ICON_ROW, ink);
        tooltip(&response, name, None);
        response
    };
    if button(first, icon::GRID_FOUR, &t!("cmd-view-browser")).clicked() {
        out.commands.push(Command::new("view.browser"));
    }
    let name = t!("view-menu");
    let menu = button(last, icon::DOTS_THREE, &name);
    let item = |name, text: TextId, key| MenuEntry::item(Command::new(name), text.text()).key(key);
    let mut entries = open_entries();
    entries.extend([
        MenuEntry::item(Command::new("view.browser"), t!("cmd-view-browser")),
        MenuEntry::Line,
        item("view.filmstrip", text_id!("cmd-view-filmstrip"), "Shift+T"),
        item("view.tools", text_id!("cmd-view-tools"), "Shift+E"),
        item("view.info", text_id!("cmd-view-info"), "I"),
        MenuEntry::Line,
        item(
            "window.full_screen",
            text_id!("cmd-window-full-screen"),
            "F11",
        ),
        MenuEntry::Line,
        item("app.settings", text_id!("cmd-app-settings"), "Ctrl+,"),
    ]);
    if let Some(chosen) = Menu::button(&menu).name(&name).show(&entries) {
        out.commands.push(chosen.clone());
    }
    for rect in [first, last] {
        out.strip.interactive.push(StripRect {
            x: rect.left() * cx.scale,
            y: rect.top() * cx.scale,
            width: rect.width() * cx.scale,
            height: rect.height() * cx.scale,
        });
    }
}

pub(crate) fn window_buttons(ui: &Ui, cx: &ScreenCx<'_>, theme: &Theme, strip: &StripLayout) {
    for (button, rect) in &strip.buttons {
        let rect = Rect::from_min_size(
            pos2(rect.x, rect.y) / cx.scale,
            vec2(rect.width, rect.height) / cx.scale,
        );
        let hovered = cx.window.viewer.hover == Some(*button);
        let color = &theme.color;
        let (fill, line) = match button {
            StripButton::Close if hovered => (color.danger_fill, color.on_danger),
            _ if hovered => (color.hover, color.text),
            _ => (Color32::TRANSPARENT, color.text_secondary),
        };
        ui.painter().rect_filled(rect, 0.0, fill);
        let (icon, name) = match button {
            StripButton::Minimize => (icon::MINUS, text_id!("view-minimize")),
            StripButton::Maximize if cx.window.viewer.maximized => {
                (icon::COPY_SIMPLE, text_id!("view-restore"))
            }
            StripButton::Maximize => (icon::SQUARE, text_id!("view-maximize")),
            StripButton::Close => (icon::X, text_id!("view-close")),
        };
        paint_button(ui, rect, icon, line, name);
    }
}

/// The system takes the clicks. Screen readers find the button here.
fn paint_button(ui: &Ui, rect: Rect, icon: Icon, color: Color32, name: TextId) {
    let response = ui.interact(rect, Id::unique(name.0), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, name.text()));
    icon.paint(ui.painter(), rect.center(), size::ICON_ROW, color);
}

fn texts(
    ui: &Ui,
    cx: &ScreenCx<'_>,
    theme: &Theme,
    facts: &Facts,
    room: Rect,
    middle: f32,
    out: &mut ScreenOut,
) {
    let calm = cx.window.viewer.look.calm;
    let color = &theme.color;
    let (first, second) = (color.text, color.text_secondary);
    let end = cx.window.viewer.moves.end().map(|end| match end {
        moves::End::First => t!("view-first-item"),
        moves::End::Last => t!("view-last-item"),
    });
    // From the right, the least important one last.
    let [has_folder, has_position, has_pixels, has_zoom] = cx.window.viewer.options.strip_items;
    let mut right = vec![];
    right.extend(
        facts
            .percent()
            .filter(|_| has_zoom)
            .map(|text| (text, second)),
    );
    right.extend(
        facts
            .dimensions()
            .filter(|_| has_pixels)
            .map(|text| (text, second)),
    );
    right.extend(facts.stats.iter().rev().map(|text| (text.clone(), second)));
    match end {
        Some(end) => right.push((end, first)),
        // The last place stays when the others leave.
        None if !has_position => right.push((String::new(), second)),
        None => {
            // Together, so that the page stays when the others leave.
            let parts = [facts.page.as_deref(), facts.counter.as_deref()];
            let parts: Vec<&str> = parts.into_iter().flatten().collect();
            if !parts.is_empty() {
                right.push((parts.join("    "), second));
            }
        }
    }
    let measure = |text: &str, style: TextStyle| {
        let job = style.line(text, Color32::PLACEHOLDER, f32::INFINITY);
        ui.painter().layout_job(job).size().x
    };
    let figure = |text: &str| measure(text, TextStyle::Figure);
    let mut wide: f32 = right.iter().map(|(text, _)| figure(text) + GAP).sum();
    // The counter is the last to go.
    while right.len() > 1 && room.width() - wide < NAME {
        let (text, _) = right.remove(right.len() - 2);
        wide -= figure(&text) + GAP;
    }
    let mut folder = Some(facts.folder.as_str()).filter(|folder| has_folder && !folder.is_empty());
    let mut left = 0.0;
    if let Some(name) = folder {
        left = measure(name, TextStyle::Small).min(room.width() / 4.0) + GAP;
        if room.width() - wide - left < NAME {
            folder = None;
            left = 0.0;
        }
    }

    let mut x = room.right();
    // The name and the counter stay where they are when the others leave.
    for (index, (text, color)) in right.iter().enumerate() {
        let width = figure(text);
        if !calm || index + 1 == right.len() {
            label(
                ui,
                pos2(x - width, room.center().y),
                text,
                TextStyle::Figure,
                *color,
            );
        }
        x -= width + GAP;
    }
    if let Some(name) = folder.filter(|_| !calm) {
        let row = Rect::from_min_max(
            pos2(room.left(), room.top()),
            pos2(room.left() + left - GAP, room.bottom()),
        );
        // The way to the folder.
        let id = ui.scope_id().with("folder button");
        let button = ui.interact(row, id, Sense::click());
        button.widget_info(|| {
            WidgetInfo::labeled(Role::Button, true, text_id!("cmd-view-browser").text())
        });
        let ink = if button.hovered() { first } else { second };
        name_label(ui, row, name, ink);
        if button.clicked() {
            out.commands.push(Command::new("view.browser"));
        }
        out.strip.interactive.push(StripRect {
            x: row.left() * cx.scale,
            y: row.top() * cx.scale,
            width: row.width() * cx.scale,
            height: row.height() * cx.scale,
        });
    }
    // In the middle of the window, or as near to it as the others allow.
    let free = (room.left() + left, x);
    let width = measure(&facts.name, TextStyle::Small).min(free.1 - free.0);
    let start = (middle - width / 2.0).clamp(free.0, (free.1 - width).max(free.0));
    let row = Rect::from_min_size(pos2(start, room.top()), vec2(width.max(0.0), room.height()));
    name_label(ui, row, &facts.name, first);
}

fn label(ui: &Ui, left: egui::Pos2, text: &str, style: TextStyle, color: Color32) {
    let galley = ui
        .painter()
        .layout_job(style.line(text, color, f32::INFINITY));
    let rect = Align2::LEFT_CENTER.anchor_size(left, galley.size());
    let response = ui.interact(rect, ui.scope_id().with(text), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, text));
    ui.painter().galley(rect.min, galley, color);
}

/// Cut in the middle, with the whole name as a tooltip. `NameLabel` has the colours of the theme,
/// which may not suit the canvas.
fn name_label(ui: &Ui, row: Rect, name: &str, color: Color32) {
    if name.is_empty() || row.width() <= 0.0 {
        return;
    }
    // A bit more, or rounding would cut a name that just fits.
    let shown = fit_name(ui.ctx(), name, TextStyle::Small, row.width() + 1.0);
    let line = TextStyle::Small.line(&*shown.text, color, f32::INFINITY);
    let galley = ui.painter().layout_job(line);
    let rect = Align2::CENTER_CENTER.anchor_size(row.center(), galley.size());
    let id = ui.scope_id().with(("name", name));
    let response = ui.interact(rect, id, Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, name));
    ui.painter().galley(rect.min, galley, color);
    if shown.cut {
        tooltip(&response, name, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_buttons_stand_at_the_right_end() {
        let strip = strip_layout(1800.0, 1.5, StripEnds::default());
        assert_eq!(strip.height, 48.0);
        let close = strip.buttons[0];
        assert_eq!(close.0, StripButton::Close);
        assert_eq!((close.1.x, close.1.width), (1731.0, 69.0));
        assert_eq!(strip.buttons[2].1.x, 1593.0);
        let ends = StripEnds {
            system_buttons: true,
            ..StripEnds::default()
        };
        assert!(strip_layout(1800.0, 1.0, ends).buttons.is_empty());
        let ends = StripEnds {
            buttons_on_left: true,
            ..StripEnds::default()
        };
        let strip = strip_layout(1800.0, 1.0, ends);
        assert_eq!((strip.buttons[0].1.x, strip.buttons[2].1.x), (0.0, 92.0));
    }
}
