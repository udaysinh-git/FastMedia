//! The list of places at the left of the grid: folders and disks of this computer, and servers.
//!
//! In a narrow window it lies over the grid and goes away with the next choice.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{
    Align, Area, Context, CursorIcon, EventFilter, Id, Key, Order, Rect, Response, Role,
    ScrollArea, Sense, Shape, Stroke, StrokeKind, Ui, UiBuilder, WidgetInfo, pos2, vec2,
};
use fm_config::{Connection, Sidebar};
use fm_core::{ListState, SetId};
use fm_engine::FoundServer;
use fm_ui::t;
use fm_ui::text::fit_name;
use fm_ui::theme::{
    ControlKind, ControlState, Icon, Surface, TextStyle, icon, radius, size, space,
};
use fm_ui::widgets::{Menu, MenuEntry, tooltip};

use crate::browser::BrowserState;
use crate::commands::Command;
use crate::places::tree::{self, Caret, Folder, Line};
use crate::places::{self, PlaceState, pinned};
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
const CARET: f32 = 18.0;
/// The indent of the deepest folders leaves this for the icon and the name.
const NAME: f32 = 140.0;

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

/// `room` is the space between header and status bar.
pub(crate) fn show(
    ui: &mut Ui,
    cx: &ScreenCx<'_>,
    browser: &BrowserState,
    room: Rect,
    out: &mut ScreenOut,
) {
    places::read(cx.engine);
    #[cfg(feature = "automation")]
    cx.window.places.forget_rows();
    let is_removed = browser.folder().is_some_and(places::is_removed);
    let mut side = cx.window.places.side.borrow_mut();
    if std::mem::replace(&mut side.was_removed, is_removed) && !is_removed {
        // Its drive is back.
        out.commands.push(Command::new("browse.reload"));
    }
    drop(side);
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
        let size = vec2(ui.available_width(), theme.row_height());
        let (_, rect) = ui.allocate_space(size);
        let name = t!("cmd-app-settings");
        let row = Row::new(icon::GEAR, &name);
        let id = ui.scope_id().with("settings");
        if row.show(ui, cx, id, rect).clicked() {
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

/// What the sidebar of a window follows.
#[derive(Default)]
pub(crate) struct Side {
    /// The folder in the browser whose way was opened, and its place.
    followed: Option<(Arc<str>, Arc<str>)>,
    /// Has to come on screen once it is in the list.
    wanted: Option<Arc<str>>,
    /// The place where the user has clicked last. A folder can be below several.
    chosen: Option<Arc<str>>,
    /// The set whose folders the tree knows.
    seen: Option<(SetId, u64)>,
    /// The drive of the open folder is gone.
    was_removed: bool,
}

/// A row that has folders below it and nothing above.
struct Place {
    /// Of the place, not of the folder: a pin and a disk can be the same folder.
    id: Arc<str>,
    top: Folder,
    kind: Kind,
}

enum Kind {
    /// With its position.
    Pin {
        index: usize,
        is_missing: bool,
    },
    Local(Icon),
    Server(Box<Connection>, PlaceState),
}

enum Item {
    Title(String),
    /// With the index of its place.
    Folder(usize, Line),
    Add,
    /// A server that announces itself and is not saved.
    Found(FoundServer),
}

fn all_places() -> Vec<Place> {
    let place = |kind: &str, path: PathBuf, name: &str, what| {
        let top = Folder::new(path, name);
        let id = format!("{kind} {}", top.key).into();
        Place {
            id,
            top,
            kind: what,
        }
    };
    let pins = pinned::all().into_iter().enumerate().map(|(index, path)| {
        let name = places::trail(&path).into_iter().next();
        let name = name.map(|(name, _)| name).unwrap_or_default();
        let is_missing = pinned::is_missing(&path);
        let name = name.trim_end_matches('\\');
        place("pin", path, name, Kind::Pin { index, is_missing })
    });
    let mut all: Vec<Place> = pins.collect();
    let local = places::local();
    all.extend(local.iter().map(|known| {
        let kind = Kind::Local(known.icon());
        place("local", known.path.clone(), &known.name(), kind)
    }));
    all.extend(places::saved().iter().map(|connection| {
        let kind = Kind::Server(
            Box::new(connection.clone()),
            places::state(&connection.id()),
        );
        let folder = places::first_folder(connection);
        place("server", folder, &connection.to_string(), kind)
    }));
    all
}

/// The place that the folder is in: the one where the user was before, or the nearest.
fn place_of(all: &[Place], way: &[Folder], chosen: Option<&str>) -> Option<usize> {
    let depth = |place: &Place| way.iter().position(|step| step.key == place.top.key);
    let is_chosen = |place: &&Place| Some(&*place.id) == chosen && depth(place).is_some();
    if let Some(chosen) = all.iter().position(|place| is_chosen(&place)) {
        return Some(chosen);
    }
    let deep = all.iter().enumerate();
    let deep = deep.filter_map(|(index, place)| Some((depth(place)?, index)));
    // The first of those that are the same folder.
    let nearest = deep.max_by_key(|(depth, index)| (*depth, std::cmp::Reverse(*index)));
    if let Some((_, index)) = nearest {
        return Some(index);
    }
    // Above the folder where the connection begins.
    let server = places::id_of(&way.last()?.path)?;
    let is_same = |place: &Place| match &place.kind {
        Kind::Server(connection, _) => connection.id() == server,
        _ => false,
    };
    all.iter().position(is_same)
}

/// Opens the way to the folder in the browser, and lists again what has changed there.
fn follow(cx: &ScreenCx<'_>, browser: &BrowserState, place: &Place, way: &[Folder]) {
    let mut side = cx.window.places.side.borrow_mut();
    let Some(target) = way.last() else { return };
    let set = cx.window.set.and_then(|set| cx.engine.snapshot(set));
    let set = set.filter(|set| !matches!(set.state, ListState::Listing { .. }));
    let seen = set.map(|set| (set.id, set.rev));
    if seen.is_some() && seen != side.seen {
        side.seen = seen;
        tree::refresh(cx.engine, target);
    }
    let now = Some((Arc::clone(&target.key), Arc::clone(&place.id)));
    if side.followed == now || !cx.window.settings.browser.tree_follows {
        return;
    }
    // One question to a server at a time, or it would ask for the password twice.
    let is_there = match places::id_of(&target.path) {
        Some(id) => places::state(&id) == PlaceState::Connected,
        None => browser.folder() == browser.target(),
    };
    let start = way.iter().position(|step| step.key == place.top.key);
    let Some(start) = start.filter(|_| is_there) else {
        return;
    };
    side.followed = now;
    side.wanted = Some(Arc::clone(&target.key));
    drop(side);
    for step in way.iter().take(way.len() - 1).skip(start) {
        tree::open(cx.engine, &place.id, step, false);
    }
}

fn rows(ui: &mut Ui, cx: &ScreenCx<'_>, browser: &BrowserState, out: &mut ScreenOut) {
    let all = all_places();
    let way = browser.target().map(tree::way).unwrap_or_default();
    let chosen = cx.window.places.side.borrow().chosen.clone();
    let current = place_of(&all, &way, chosen.as_deref());
    if let Some(place) = current.and_then(|index| all.get(index)) {
        follow(cx, browser, place, &way);
    }
    let mut items = Vec::new();
    let mut title = None;
    for (index, place) in all.iter().enumerate() {
        let section = match place.kind {
            Kind::Pin { .. } => t!("sidebar-pinned"),
            Kind::Local(_) => t!("places-title"),
            Kind::Server(..) => t!("places-connections"),
        };
        if title.as_ref() != Some(&section) {
            items.push(Item::Title(section.clone()));
            title = Some(section);
        }
        let way = if current == Some(index) { &*way } else { &[] };
        let lines = tree::lines(&place.id, &place.top, way);
        items.extend(lines.into_iter().map(|line| Item::Folder(index, line)));
    }
    if title != Some(t!("places-connections")) {
        items.push(Item::Title(t!("places-connections")));
    }
    items.push(Item::Add);
    let found = places::found();
    if !found.is_empty() {
        items.push(Item::Title(t!("places-found")));
        items.extend(found.into_iter().map(Item::Found));
    }

    let height = cx.theme.row_height();
    let size = vec2(ui.available_width(), height * items.len() as f32);
    let (_, all_rows) = ui.allocate_space(size);
    let list = List {
        all: &all,
        items: &items,
        selected: selected(&items, current, &way),
        rows: all_rows,
        height,
        scope: ui.scope_id(),
    };
    list.keys(ui, cx);
    let wanted = cx.window.places.side.borrow().wanted.clone();
    let clip = ui.clip_rect();
    for (index, item) in items.iter().enumerate() {
        let rect = list.rect(index);
        if list.selected == Some(index)
            && matches!(item, Item::Folder(_, line) if Some(&line.folder.key) == wanted.as_ref())
        {
            cx.window.places.side.borrow_mut().wanted = None;
            // With the folders above it, when it was not on screen.
            let align = (!clip.contains_rect(rect)).then_some(Align::Center);
            ui.scroll_to_rect(rect, align);
        }
        let has_focus = ui.memory(|memory| memory.has_focus(list.id(index)));
        if clip.intersects(rect) || has_focus {
            list.show(ui, cx, index, out);
        }
    }
    list.drag(ui, cx);
}

/// The deepest row on the way to the folder in the browser.
fn selected(items: &[Item], place: Option<usize>, way: &[Folder]) -> Option<usize> {
    let rows = items.iter().enumerate().filter_map(|(index, item)| {
        let Item::Folder(of, line) = item else {
            return None;
        };
        let is_top = line.depth == 0;
        let is_on_way = is_top || way.iter().any(|step| step.key == line.folder.key);
        (Some(*of) == place && is_on_way).then_some((line.depth, index))
    });
    rows.max_by_key(|(depth, _)| *depth).map(|(_, index)| index)
}

struct List<'a> {
    all: &'a [Place],
    items: &'a [Item],
    selected: Option<usize>,
    /// Of all rows together.
    rows: Rect,
    height: f32,
    scope: Id,
}

/// The id of the row that has the focus, so that the window sends it the arrows.
fn focus_note() -> Id {
    Id::unique("sidebar focus")
}

/// Whether a row takes the arrows.
pub(crate) fn takes_arrows(ctx: &Context) -> bool {
    let row = ctx.data(|data| data.get_temp::<Id>(focus_note()));
    row.is_some() && row == ctx.memory(|memory| memory.focused())
}

impl List<'_> {
    fn rect(&self, index: usize) -> Rect {
        let top = self.rows.top() + index as f32 * self.height;
        let size = vec2(self.rows.width(), self.height);
        Rect::from_min_size(pos2(self.rows.left(), top), size)
    }

    fn id(&self, index: usize) -> Id {
        match self.items.get(index) {
            Some(Item::Folder(place, line)) => {
                let place = self.all.get(*place).map(|place| &place.id);
                self.scope.with((place, &line.folder.key))
            }
            Some(Item::Title(text)) => self.scope.with(text),
            Some(Item::Found(one)) => self.scope.with(("found", &one.host, one.port, &one.name)),
            _ => self.scope.with("add"),
        }
    }

    /// Up and Down go from row to row. Right opens a branch and goes inside, Left closes it and goes
    /// to the folder above.
    fn keys(&self, ui: &Ui, cx: &ScreenCx<'_>) {
        let focused = ui.memory(|memory| memory.focused());
        let mut rows = (0..self.items.len()).filter(|index| {
            let is_row = !matches!(self.items.get(*index), Some(Item::Title(_)));
            is_row && Some(self.id(*index)) == focused
        });
        let Some((focused, at)) = focused.zip(rows.next_back()) else {
            return;
        };
        ui.data_mut(|data| data.insert_temp(focus_note(), focused));
        let filter = EventFilter {
            horizontal_arrows: true,
            vertical_arrows: true,
            ..EventFilter::default()
        };
        ui.memory_mut(|memory| memory.set_focus_lock_filter(focused, filter));
        let pressed = [
            Key::ArrowUp,
            Key::ArrowDown,
            Key::ArrowLeft,
            Key::ArrowRight,
        ];
        let pressed = ui.input(|input| pressed.into_iter().find(|key| input.key_pressed(*key)));
        let Some(pressed) = pressed else { return };
        let is_row = |index: &usize| !matches!(self.items.get(*index), Some(Item::Title(_)));
        let next = || (at + 1..self.items.len()).find(is_row);
        let to = match (pressed, self.items.get(at)) {
            (Key::ArrowUp, _) => (0..at).rev().find(is_row),
            (Key::ArrowDown, _) => next(),
            (Key::ArrowRight, Some(Item::Folder(_, line))) if line.caret == Caret::Closed => {
                self.toggle(cx, at);
                None
            }
            (Key::ArrowRight, Some(Item::Folder(_, line))) if line.caret == Caret::Open => {
                let is_inside = |index: &usize| match self.items.get(*index) {
                    Some(Item::Folder(_, inside)) => inside.depth > line.depth,
                    _ => false,
                };
                next().filter(is_inside)
            }
            (Key::ArrowLeft, Some(Item::Folder(_, line))) if line.caret == Caret::Open => {
                self.toggle(cx, at);
                None
            }
            (Key::ArrowLeft, Some(Item::Folder(_, line))) => {
                let above = |index: &usize| match self.items.get(*index) {
                    Some(Item::Folder(_, above)) => above.depth < line.depth,
                    _ => false,
                };
                (0..at).rev().find(above).filter(|_| line.depth > 0)
            }
            _ => None,
        };
        if let Some(to) = to {
            ui.memory_mut(|memory| memory.request_focus(self.id(to)));
            ui.scroll_to_rect(self.rect(to), None);
        }
        ui.ctx().request_repaint();
    }

    fn toggle(&self, cx: &ScreenCx<'_>, index: usize) {
        let Some(Item::Folder(place, line)) = self.items.get(index) else {
            return;
        };
        let Some(place) = self.all.get(*place) else {
            return;
        };
        match line.caret {
            Caret::Open => tree::close(&place.id, &line.folder),
            Caret::Closed => tree::open(cx.engine, &place.id, &line.folder, true),
            Caret::None => {}
        }
    }

    fn show(&self, ui: &mut Ui, cx: &ScreenCx<'_>, index: usize, out: &mut ScreenOut) {
        let rect = self.rect(index);
        let id = self.id(index);
        let (place, line) = match self.items.get(index) {
            Some(Item::Folder(place, line)) => (*place, line),
            Some(Item::Title(text)) => return title(ui, cx, id, rect, text),
            Some(Item::Found(one)) => {
                if Row::new(icon::CLOUD, &one.name)
                    .show(ui, cx, id, rect)
                    .clicked()
                {
                    let address = format!("{}\n{}", places::address_of(one), one.name);
                    out.commands.push(with("places.add", &address));
                }
                return;
            }
            _ => {
                let name = t!("cmd-places-add");
                let row = Row::new(icon::PLUS, &name);
                if row.show(ui, cx, id, rect).clicked() {
                    out.commands.push(Command::new("places.add"));
                }
                return;
            }
        };
        let Some(place) = self.all.get(place) else {
            return;
        };
        if line.is_unknown {
            tree::open(cx.engine, &place.id, &line.folder, false);
        }
        let mut row = Row {
            selected: self.selected == Some(index),
            depth: line.depth,
            caret: line.caret,
            ..Row::new(icon::FOLDER, &line.folder.name)
        };
        if line.depth == 0 {
            match &place.kind {
                Kind::Pin { is_missing, .. } => {
                    row.is_missing = *is_missing;
                    row.is_dragged = true;
                }
                Kind::Local(icon) => row.icon = *icon,
                Kind::Server(_, state) => {
                    row.icon = icon::CLOUD;
                    row.state = Some(*state);
                }
            }
        }
        let response = row.show(ui, cx, id, rect);
        let caret = row.caret_rect(rect);
        #[cfg(feature = "automation")]
        {
            let note = |name: &str, at: egui::Pos2| {
                cx.window.places.note_row(name, (at * cx.scale).into());
            };
            note(&line.folder.name, rect.center());
            note(&format!("{} caret", line.folder.name), caret.center());
        }
        if line.caret != Caret::None {
            let name = if line.caret == Caret::Open {
                t!("sidebar-collapse")
            } else {
                t!("sidebar-expand")
            };
            // Not a stop for Tab: the arrows do the same on the row.
            let caret = ui.interact(caret, id.with("caret"), Sense::CLICK);
            caret.widget_info(|| WidgetInfo::labeled(Role::Button, true, &name));
            if caret.clicked() {
                self.toggle(cx, index);
                response.request_focus();
                ui.ctx().request_repaint();
            }
        }
        let path = line.folder.path.to_string_lossy();
        if response.clicked() {
            cx.window.places.side.borrow_mut().chosen = Some(Arc::clone(&place.id));
            out.commands.push(with("places.open", &path));
        } else if response.middle_clicked() {
            out.commands.push(with("browse.open_in_window", &path));
        }
        if response.hovered() || response.context_menu_opened() {
            let entries = menu(place, line, &path);
            if let Some(chosen) = Menu::context(&response).show(&entries) {
                out.commands.push(chosen.clone());
            }
        }
    }

    /// Shows where a pin would go and puts it there.
    fn drag(&self, ui: &Ui, cx: &ScreenCx<'_>) {
        // The rows of the pins, each with those of its folders.
        let tops = self.items.iter().enumerate().filter_map(|(row, item)| {
            let Item::Folder(place, line) = item else {
                return None;
            };
            let place = self.all.get(*place).filter(|_| line.depth == 0)?;
            match place.kind {
                Kind::Pin { index, .. } => Some((index, row)),
                _ => None,
            }
        });
        let tops: Vec<(usize, usize)> = tops.collect();
        let dragged = tops.iter().find_map(|(index, row)| {
            let response = ui.ctx().read_response(self.id(*row))?;
            (response.dragged() || response.drag_stopped()).then_some((*index, response))
        });
        let Some((from, response)) = dragged else {
            return;
        };
        let Some(at) = response.interact_pointer_pos() else {
            return;
        };
        let end = |row: usize| {
            let after = self.items.iter().skip(row + 1);
            let own =
                after.take_while(|item| matches!(item, Item::Folder(_, line) if line.depth > 0));
            self.rect(row + own.count()).bottom()
        };
        let before = tops.iter().find(|(_, row)| {
            let middle = (self.rect(*row).top() + end(*row)) / 2.0;
            at.y < middle
        });
        let last = tops.last().map_or(self.rows.top(), |(_, row)| end(*row));
        let (to, y) = match before {
            Some((index, row)) => (*index, self.rect(*row).top()),
            None => (tops.len(), last),
        };
        if response.drag_stopped() {
            pinned::put(from, to);
            ui.ctx().request_repaint();
            return;
        }
        let line = Stroke::new(space::S2, cx.theme.color.accent);
        ui.painter()
            .hline(self.rows.x_range().shrink(space::S8), y, line);
    }
}

fn menu(place: &Place, line: &Line, path: &str) -> Vec<MenuEntry<Command>> {
    let mut entries = vec![
        MenuEntry::item(with("places.open", path), t!("places-open")),
        MenuEntry::item(
            with("browse.open_in_window", path),
            t!("sidebar-open-in-window"),
        ),
    ];
    let (pin, title) = pinned::offer(Some(&line.folder.path), Some(path));
    entries.push(MenuEntry::item(pin, title));
    if let (Kind::Server(connection, state), 0) = (&place.kind, line.depth) {
        let id = connection.id();
        entries.push(MenuEntry::Line);
        entries.push(MenuEntry::item(
            with("places.edit", &id),
            t!("cmd-places-edit"),
        ));
        if *state != PlaceState::Idle {
            let title = t!("cmd-places-disconnect");
            entries.push(MenuEntry::item(with("places.disconnect", &id), title));
        }
        entries.push(MenuEntry::Line);
        let saved = places::saved();
        let is_own = |known: Option<&Connection>| known.is_some_and(|known| known.id() == id);
        if !is_own(saved.first()) {
            let title = t!("cmd-places-move-up");
            entries.push(MenuEntry::item(with("places.move_up", &id), title));
        }
        if !is_own(saved.last()) {
            let title = t!("cmd-places-move-down");
            entries.push(MenuEntry::item(with("places.move_down", &id), title));
        }
        entries.push(MenuEntry::item(
            with("places.remove", &id),
            t!("cmd-places-remove"),
        ));
    }
    entries
}

fn title(ui: &Ui, cx: &ScreenCx<'_>, id: Id, rect: Rect, text: &str) {
    let response = ui.interact(rect, id, Sense::hover());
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
    depth: usize,
    caret: Caret,
    /// A pin whose folder is not there.
    is_missing: bool,
    /// Can be pulled to another place.
    is_dragged: bool,
}

impl<'a> Row<'a> {
    fn new(icon: Icon, name: &'a str) -> Self {
        Self {
            icon,
            name,
            selected: false,
            state: None,
            depth: 0,
            caret: Caret::None,
            is_missing: false,
            is_dragged: false,
        }
    }

    fn caret_rect(&self, rect: Rect) -> Rect {
        // Deep folders keep some room for their names.
        let most = (rect.width() - NAME).max(0.0);
        let left = (self.depth as f32 * space::S12).min(most);
        let at = pos2(rect.left() + space::S8 + left, rect.top());
        Rect::from_min_size(at, vec2(CARET, rect.height()))
    }

    fn show(&self, ui: &Ui, cx: &ScreenCx<'_>, id: Id, rect: Rect) -> Response {
        let theme = cx.theme;
        let sense = if self.is_dragged {
            Sense::click_and_drag()
        } else {
            Sense::click()
        };
        let response = ui.interact(rect, id, sense);
        let mark = if self.is_missing {
            Some(t!("sidebar-missing"))
        } else {
            self.state.and_then(label)
        };
        let spoken = match &mark {
            Some(mark) => format!("{}, {mark}", self.name),
            None => self.name.to_owned(),
        };
        response.widget_info(|| WidgetInfo::selected(Role::Button, true, self.selected, &spoken));
        let pressed = self.selected || response.is_pointer_button_down_on();
        let state = if pressed {
            ControlState::Pressed
        } else if response.hovered() || response.has_focus() {
            ControlState::Hover
        } else {
            ControlState::Rest
        };
        let look = theme.control(Surface::Window, ControlKind::Quiet, state);
        let muted = theme.color.text_muted;
        let ink = |usual| if self.is_missing { muted } else { usual };
        let plate = rect.shrink2(vec2(space::S8, 0.0));
        let border = if response.has_focus() {
            Stroke::new(theme.line_width(), theme.color.line_strong)
        } else {
            look.border
        };
        ui.painter().rect(
            plate,
            radius::CONTROL,
            look.fill,
            border,
            StrokeKind::Inside,
        );
        let caret = self.caret_rect(rect);
        let middle = rect.center().y;
        let icon = match self.caret {
            Caret::None => None,
            Caret::Closed => Some(icon::CARET_RIGHT),
            Caret::Open => Some(icon::CARET_DOWN),
        };
        if let Some(icon) = icon {
            icon.paint(ui.painter(), caret.center(), space::S12, muted);
        }
        let left = caret.right();
        let at = pos2(left + size::ICON_ROW / 2.0, middle);
        self.icon
            .paint(ui.painter(), at, size::ICON_ROW, ink(look.icon));
        let start = left + size::ICON_ROW + space::S8;
        let room = plate.right() - space::S8 - start;
        let room = room - self.state.map_or(0.0, |_| size::ICON_ROW + space::S8);
        let name = fit_name(ui.ctx(), self.name, TextStyle::Body, room);
        let text = ink(look.text);
        let line = TextStyle::Body.line(&*name.text, text, f32::INFINITY);
        let galley = ui.painter().layout_job(line);
        let at = pos2(start, middle - galley.size().y / 2.0);
        ui.painter().galley(at, galley, text);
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

#[cfg(all(test, feature = "automation"))]
pub(crate) mod tests;
