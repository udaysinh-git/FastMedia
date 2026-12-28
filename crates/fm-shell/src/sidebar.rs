//! The list of places at the left of the grid: folders and disks of this computer, and servers.
//!
//! In a narrow window it lies over the grid and goes away with the next choice.

use std::time::{Duration, Instant};

use egui::{
    Area, Context, CursorIcon, Id, Order, Rect, Response, Role, ScrollArea, Sense, Shape, Stroke,
    StrokeKind, Ui, UiBuilder, WidgetInfo, pos2, vec2,
};
use fm_config::Sidebar;
use fm_ui::t;
use fm_ui::text::fit_name;
use fm_ui::theme::{
    ControlKind, ControlState, Icon, Surface, TextStyle, icon, radius, size, space,
};
use fm_ui::widgets::{Menu, MenuEntry, tooltip};

use crate::browser::BrowserState;
use crate::commands::Command;
use crate::places::{self, PlaceState};
use crate::screen::{ScreenCx, ScreenOut};

/// Narrower windows have no room beside the grid.
const WIDE: f32 = 800.0;
/// Of the edge that the pointer drags.
const HANDLE: f32 = 6.0;
/// A connection that takes less shows no movement.
const PATIENT: Duration = Duration::from_millis(400);
/// One turn of the arc.
const TURN: f32 = 1.0;
const DOT: f32 = 3.0;

/// The width that the grid gives up, in points.
pub(crate) fn width(window: f32) -> f32 {
    let sidebar = places::sidebar();
    if sidebar.shown && window >= WIDE {
        sidebar.width as f32
    } else {
        0.0
    }
}

pub(crate) fn is_over(window: f32) -> bool {
    window < WIDE
}

/// Whether a row has the focus, so that the arrows go to the next one.
pub(crate) fn has_focus(ctx: &Context) -> bool {
    let focused = ctx.memory(|memory| memory.focused());
    focused.is_some() && ctx.data(|data| data.get_temp(focused_row())) == focused
}

fn focused_row() -> Id {
    Id::unique("focused row of the sidebar")
}

/// `room` is the space between header and status bar.
pub(crate) fn show(
    ui: &mut Ui,
    cx: &ScreenCx<'_>,
    browser: &BrowserState,
    room: Rect,
    out: &mut ScreenOut,
) {
    places::read(cx.engine);
    let beside = width(room.width());
    if beside > 0.0 {
        let place = Rect::from_min_size(room.min, vec2(beside, room.height()));
        let builder = UiBuilder::new().max_rect(place).id_salt("sidebar");
        ui.scope_builder(builder, |ui| contents(ui, cx, browser, place, out));
        handle(ui, place);
    } else if is_over(room.width()) && browser.sidebar_over {
        let wide = places::sidebar().width as f32;
        let wide = wide.min(room.width() - space::S48);
        let place = Rect::from_min_size(room.min, vec2(wide, room.height()));
        let area = Area::new(Id::unique("sidebar"))
            .order(Order::Middle)
            .fixed_pos(place.min)
            .constrain(false)
            .fade_in(false);
        let shown = area.show(ui.ctx(), |ui| {
            ui.allocate_rect(place, Sense::click());
            contents(ui, cx, browser, place, out);
        });
        let outside = ui.input(|input| {
            let at = input.pointer.interact_pos();
            input.pointer.any_pressed() && at.is_some_and(|at| room.contains(at))
        });
        if outside && !shown.response.contains_pointer() && !egui::Popup::is_any_open(ui.ctx()) {
            out.commands.push(Command {
                arg: Some("off".into()),
                ..Command::new("browse.sidebar")
            });
        }
    }
}

fn handle(ui: &Ui, place: Rect) {
    let edge = Rect::from_center_size(place.right_center(), vec2(HANDLE, place.height()));
    let id = ui.scope_id().with("sidebar edge");
    let response = ui.interact(edge, id, Sense::drag());
    if response.hovered() || response.dragged() {
        ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
    }
    if let Some(at) = response
        .interact_pointer_pos()
        .filter(|_| response.dragged())
    {
        let width = f64::from(at.x - place.left());
        let sidebar = Sidebar { shown: true, width };
        places::set_sidebar(sidebar, false);
        ui.ctx().request_repaint();
    }
    if response.drag_stopped() {
        places::set_sidebar(places::sidebar(), true);
    }
}

fn contents(
    ui: &mut Ui,
    cx: &ScreenCx<'_>,
    browser: &BrowserState,
    place: Rect,
    out: &mut ScreenOut,
) {
    let theme = cx.theme;
    let color = &theme.color;
    ui.painter().rect_filled(place, 0.0, color.panel);
    let line = Stroke::new(theme.line_width(), color.line);
    let edge = place.right() - theme.line_width() / 2.0;
    ui.painter().vline(edge, place.y_range(), line);

    let foot = place.bottom() - theme.row_height() - space::S8;
    let right = place.right() - theme.line_width();
    let rest = Rect::from_min_max(
        pos2(place.left(), place.top() + space::S4),
        pos2(right, foot),
    );
    let builder = UiBuilder::new().max_rect(rest).id_salt("sidebar rows");
    ui.scope_builder(builder, |ui| {
        ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| rows(ui, cx, browser, out));
    });
    ui.painter().hline(place.left()..=right, foot, line);
    let rest = Rect::from_min_max(
        pos2(place.left(), foot + space::S4),
        pos2(right, place.bottom()),
    );
    let builder = UiBuilder::new().max_rect(rest).id_salt("sidebar foot");
    ui.scope_builder(builder, |ui| {
        let row = Row {
            icon: icon::GEAR,
            name: &t!("cmd-app-settings"),
            selected: false,
            state: None,
        };
        if row.show(ui, cx).clicked() {
            out.commands.push(Command::new("app.settings"));
        }
    });
}

fn with(name: &'static str, arg: &str) -> Command {
    Command {
        arg: Some(arg.into()),
        ..Command::new(name)
    }
}

fn rows(ui: &mut Ui, cx: &ScreenCx<'_>, browser: &BrowserState, out: &mut ScreenOut) {
    let folder = browser.target();
    let server = folder.and_then(places::id_of);
    let local = places::local();
    // The deepest place that the folder is in.
    let current = folder.filter(|_| server.is_none()).and_then(|folder| {
        let above = local.iter().filter(|place| folder.starts_with(&place.path));
        above.max_by_key(|place| place.path.components().count())
    });
    title(ui, cx, &t!("places-title"));
    for place in &*local {
        let row = Row {
            icon: place.icon(),
            name: &place.name(),
            selected: current == Some(place),
            state: None,
        };
        let response = row.show(ui, cx);
        let path = place.path.to_string_lossy();
        if response.clicked() {
            out.commands.push(with("places.open", &path));
        } else if response.middle_clicked() {
            out.commands.push(with("browse.open_in_window", &path));
        }
    }
    ui.add_space(space::S8);
    title(ui, cx, &t!("places-connections"));
    for connection in &*places::saved() {
        let id = connection.id();
        let state = places::state(&id);
        let row = Row {
            icon: icon::CLOUD,
            name: &connection.to_string(),
            selected: server.as_ref() == Some(&id),
            state: Some(state),
        };
        let response = row.show(ui, cx);
        #[cfg(feature = "automation")]
        {
            let middle = response.rect.center() * cx.scale;
            let name = connection.to_string();
            cx.window.places.note_row(&name, middle.into());
        }
        let open = with(
            "places.open",
            &places::first_folder(connection).to_string_lossy(),
        );
        if response.clicked() {
            out.commands.push(open.clone());
        } else if response.middle_clicked() {
            let folder = open.arg.clone();
            out.commands.push(Command {
                arg: folder,
                ..Command::new("browse.open_in_window")
            });
        }
        let mut entries = vec![
            MenuEntry::item(open, t!("places-open")),
            MenuEntry::item(with("places.edit", &id), t!("cmd-places-edit")),
        ];
        if state != PlaceState::Idle {
            let title = t!("cmd-places-disconnect");
            entries.push(MenuEntry::item(with("places.disconnect", &id), title));
        }
        entries.push(MenuEntry::Line);
        entries.push(MenuEntry::item(
            with("places.remove", &id),
            t!("cmd-places-remove"),
        ));
        if let Some(chosen) = Menu::context(&response).show(&entries) {
            out.commands.push(chosen.clone());
        }
    }
    let row = Row {
        icon: icon::PLUS,
        name: &t!("cmd-places-add"),
        selected: false,
        state: None,
    };
    if row.show(ui, cx).clicked() {
        out.commands.push(Command::new("places.add"));
    }
}

fn title(ui: &mut Ui, cx: &ScreenCx<'_>, text: &str) {
    let size = vec2(ui.available_width(), cx.theme.row_height());
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, text));
    let color = cx.theme.color.text_secondary;
    let line = TextStyle::Small.line(text, color, rect.width());
    let galley = ui.painter().layout_job(line);
    let at = pos2(
        rect.left() + space::S16,
        rect.center().y - galley.size().y / 2.0,
    );
    ui.painter().galley(at, galley, color);
}

struct Row<'a> {
    icon: Icon,
    name: &'a str,
    selected: bool,
    state: Option<PlaceState>,
}

impl Row<'_> {
    fn show(self, ui: &mut Ui, cx: &ScreenCx<'_>) -> Response {
        let theme = cx.theme;
        let size = vec2(ui.available_width(), theme.row_height());
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        let mark = self.state.and_then(label);
        let spoken = match &mark {
            Some(mark) => format!("{}, {mark}", self.name),
            None => self.name.to_owned(),
        };
        response.widget_info(|| WidgetInfo::selected(Role::Button, true, self.selected, &spoken));
        if response.has_focus() {
            ui.data_mut(|data| data.insert_temp(focused_row(), response.id));
        }
        let pressed = self.selected || response.is_pointer_button_down_on();
        let state = if pressed {
            ControlState::Pressed
        } else if response.hovered() || response.has_focus() {
            ControlState::Hover
        } else {
            ControlState::Rest
        };
        let look = theme.control(Surface::Window, ControlKind::Quiet, state);
        let plate = rect.shrink2(vec2(space::S8, 0.0));
        ui.painter().rect(
            plate,
            radius::CONTROL,
            look.fill,
            look.border,
            StrokeKind::Inside,
        );
        let left = plate.left() + space::S8;
        let middle = rect.center().y;
        let at = pos2(left + size::ICON_ROW / 2.0, middle);
        self.icon.paint(ui.painter(), at, size::ICON_ROW, look.icon);
        let start = left + size::ICON_ROW + space::S8;
        let room = plate.right() - space::S8 - start;
        let room = room - self.state.map_or(0.0, |_| size::ICON_ROW + space::S8);
        let name = fit_name(ui.ctx(), self.name, TextStyle::Body, room);
        let line = TextStyle::Body.line(&*name.text, look.text, f32::INFINITY);
        let galley = ui.painter().layout_job(line);
        let at = pos2(start, middle - galley.size().y / 2.0);
        ui.painter().galley(at, galley, look.text);
        if let Some(state) = self.state {
            let at = pos2(plate.right() - space::S8 - size::ICON_ROW / 2.0, middle);
            paint_state(ui, cx, state, at);
        }
        if let Some(mark) = &mark {
            tooltip(&response, mark, None);
        } else if name.cut {
            tooltip(&response, self.name, None);
        }
        response
    }
}

fn label(state: PlaceState) -> Option<String> {
    Some(match state {
        PlaceState::Idle => return None,
        PlaceState::Connecting(_) => t!("places-connecting"),
        PlaceState::Connected => t!("places-connected"),
        PlaceState::Offline => t!("places-offline"),
        PlaceState::NeedsLogin => t!("places-needs-login"),
        PlaceState::Untrusted => t!("places-untrusted"),
    })
}

fn paint_state(ui: &Ui, cx: &ScreenCx<'_>, state: PlaceState, at: egui::Pos2) {
    let color = &cx.theme.color;
    let icon = |icon: Icon, color| icon.paint(ui.painter(), at, size::ICON_ROW, color);
    match state {
        PlaceState::Idle => {}
        PlaceState::Connected => {
            ui.painter().circle_filled(at, DOT, color.text_muted);
        }
        PlaceState::Offline => icon(icon::WIFI_SLASH, color.text_muted),
        PlaceState::NeedsLogin => icon(icon::LOCK, color.accent),
        PlaceState::Untrusted => icon(icon::WARNING, color.danger),
        PlaceState::Connecting(since) => arc(ui, cx, since, at),
    }
}

fn arc(ui: &Ui, cx: &ScreenCx<'_>, since: Instant, at: egui::Pos2) {
    const POINTS: u8 = 16;
    let gone = cx.now.saturating_duration_since(since);
    if gone < PATIENT {
        ui.ctx().request_repaint_after(PATIENT - gone);
        return;
    }
    let turned = gone.as_secs_f32() / TURN;
    let points = (0..=POINTS).map(|point| {
        let part = f32::from(point) / f32::from(POINTS) * 0.75;
        let angle = (turned + part) * std::f32::consts::TAU;
        at + vec2(angle.cos(), angle.sin()) * (space::S12 / 2.0)
    });
    let stroke = Stroke::new(1.5, cx.theme.color.text_secondary);
    ui.painter().add(Shape::line(points.collect(), stroke));
    ui.ctx().request_repaint_after(Duration::from_millis(33));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_focused_row_takes_the_arrows() {
        let ctx = Context::default();
        let (row, button) = (Id::unique("a row"), Id::unique("a button"));
        assert!(!has_focus(&ctx));
        ctx.data_mut(|data| data.insert_temp(focused_row(), row));
        assert!(!has_focus(&ctx));
        ctx.memory_mut(|memory| memory.request_focus(row));
        assert!(has_focus(&ctx));
        ctx.memory_mut(|memory| memory.request_focus(button));
        assert!(!has_focus(&ctx));
    }
}
