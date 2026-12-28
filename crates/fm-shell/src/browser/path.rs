//! The path in the header: a row of folders, or a field to type in.

use std::path::{Path, PathBuf, is_separator};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use egui::text::{CCursor, CCursorRange};
use egui::{
    Align, CursorIcon, EventFilter, FocusDirection, Id, Key, Layout, Modifiers, Pos2, Rect, Role,
    Sense, TextEdit, Ui, UiBuilder, WidgetInfo, pos2, vec2,
};
use fm_core::Cancel;
use fm_engine::Engine;
use fm_ui::t;
use fm_ui::text::fit_name;
use fm_ui::theme::{TextStyle, icon, size, space};
use fm_ui::widgets::{Menu, MenuEntry, TextField};

use super::BrowserState;
use super::header::{button, command};
use crate::args::remote_url;
use crate::commands::{Command, go};
use crate::places::{self, PlaceState};
use crate::screen::{ScreenCx, ScreenOut};
use crate::startup::spawn;

/// A folder is not wider than this.
const CRUMB: f32 = 200.0;
/// Between two folders, for the caret.
const BETWEEN: f32 = 16.0;

/// Free space after the path that opens the field. The rest of the header moves the window.
const BESIDE: f32 = 160.0;
/// A menu with more folders has a field that narrows them down.
const FILTER_FROM: usize = 12;

#[derive(Default)]
pub(crate) struct State {
    pub search: go::Search,
    field: Option<Field>,
    inside: Option<Inside>,
    /// Of the menu that was opened last, so that a new one does not begin with its state.
    number: u64,
}

/// The path as text.
#[derive(Default)]
struct Field {
    text: String,
    /// What the user has typed. Tab goes on from here.
    typed: String,
    /// How often Tab was pressed since then.
    turn: usize,
    is_new: bool,
    /// It had the focus in the last pass.
    is_typing: bool,
    /// The folders in the part of the path before the last separator.
    known: Option<(String, Vec<Name>)>,
    asked: Option<(String, Receiver<Vec<Name>>)>,
}

/// Of a folder that Tab may write.
#[derive(Clone, Debug)]
struct Name {
    shown: String,
    /// An address has it with escapes.
    written: String,
}

/// The menu of the folders in one of the path.
struct Inside {
    folder: PathBuf,
    title: String,
    at: Pos2,
    number: u64,
    is_open: bool,
    asked: Option<Receiver<Vec<PathBuf>>>,
    entries: Vec<MenuEntry<Command>>,
}

/// Turns the path into a field. False when no folder is open.
pub(crate) fn open(browser: &mut BrowserState) -> bool {
    let Some(folder) = browser.folder() else {
        return false;
    };
    let text = folder.to_string_lossy().into_owned();
    browser.parts.path.inside = None;
    browser.parts.path.field = Some(Field {
        typed: text.clone(),
        text,
        is_new: true,
        ..Field::default()
    });
    true
}

pub(crate) fn close(browser: &mut BrowserState) {
    browser.parts.path.field = None;
}

/// Esc.
pub(super) fn dismiss(browser: &mut BrowserState) -> bool {
    browser.parts.path.field.take().is_some()
}

impl Field {
    /// The path up to the last separator, and what comes after it.
    fn parts(&self) -> (&str, &str) {
        let is_url = fm_engine::is_remote_url(go::unquoted(&self.typed));
        let ends = |letter: char| letter == '/' || !is_url && is_separator(letter);
        let at = self.typed.rfind(ends).map_or(0, |at| at + 1);
        self.typed.split_at(at)
    }

    /// Writes the next folder that begins like the typed name.
    fn complete(&mut self) {
        let (above, name) = self.parts();
        let Some((_, names)) = self.known.as_ref().filter(|(known, _)| known == above) else {
            return;
        };
        let start = name.to_lowercase();
        let fits = |name: &&Name| {
            name.shown.to_lowercase().starts_with(&start)
                || name.written.to_lowercase().starts_with(&start)
        };
        let count = names.iter().filter(fits).count();
        let turn = self.turn.checked_rem(count).unwrap_or(0);
        let Some(next) = names.iter().filter(fits).nth(turn) else {
            return;
        };
        let mut text = format!("{above}{}", next.written);
        // The next Tab looks inside.
        let separator = above.chars().last();
        self.turn += 1;
        if count == 1 {
            text.push(separator.unwrap_or(std::path::MAIN_SEPARATOR));
            self.typed.clone_from(&text);
            self.turn = 0;
        }
        self.text = text;
    }

    /// Tab. The names may come later.
    fn tab(&mut self, engine: &Engine, here: Option<&Path>) {
        let above = self.parts().0.to_owned();
        if self
            .known
            .as_ref()
            .is_some_and(|(known, _)| *known == above)
        {
            return self.complete();
        }
        if self
            .asked
            .as_ref()
            .is_some_and(|(asked, _)| *asked == above)
        {
            return;
        }
        let folder = if above.is_empty() {
            here.filter(|here| remote_url(here).is_none())
                .map(Path::to_owned)
        } else {
            go::read_path(&above, here)
        };
        // Tab does not connect to a server.
        let folder = folder.filter(|folder| {
            let id = places::id_of(folder);
            id.is_none_or(|id| places::state(&id) == PlaceState::Connected)
        });
        let Some(folder) = folder else { return };
        let inbox = list(engine, folder, |folder| {
            let written = match remote_url(&folder) {
                Some(url) => {
                    let url = url.trim_end_matches('/');
                    url.rsplit('/').next().unwrap_or_default().to_owned()
                }
                None => go::name_of(&folder),
            };
            Name {
                shown: go::name_of(&folder),
                written,
            }
        });
        self.asked = inbox.map(|inbox| (above, inbox));
    }

    /// Takes in the names that Tab has asked for. True when the text is another one now.
    fn arrive(&mut self) -> bool {
        let Some((above, inbox)) = &self.asked else {
            return false;
        };
        let names = match inbox.try_recv() {
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => {
                self.asked = None;
                return false;
            }
            Ok(names) => names,
        };
        self.known = Some((above.clone(), names));
        self.asked = None;
        self.complete();
        true
    }
}

/// Lists the folders inside of one on a thread, and wakes the windows after that.
fn list<T: Send + 'static>(
    engine: &Engine,
    folder: PathBuf,
    make: impl Fn(PathBuf) -> T + Send + 'static,
) -> Option<Receiver<Vec<T>>> {
    let (answer, inbox) = channel();
    let engine = engine.clone();
    let started = spawn("folders", move || {
        let folders = engine.folders_in(&folder, &Cancel::new());
        let folders = folders.unwrap_or_else(|error| {
            tracing::warn!(%error, "cannot list the folders");
            Vec::new()
        });
        // The field or the menu may be closed.
        let _ = answer.send(folders.into_iter().map(make).collect());
        places::wake();
    });
    match started {
        Ok(_) => Some(inbox),
        Err(error) => {
            tracing::warn!(%error, "cannot list the folders");
            None
        }
    }
}

fn field(
    ui: &mut Ui,
    cx: &ScreenCx<'_>,
    browser: &mut BrowserState,
    room: Rect,
    out: &mut ScreenOut,
) {
    let here = browser.folder().map(Path::to_owned);
    let slot = &mut browser.parts.path.field;
    let Some(field) = slot else { return };
    let id = Id::unique("browser path");
    let was_typing = std::mem::take(&mut field.is_typing);
    let pressed =
        |ui: &Ui, key| was_typing && ui.input_mut(|input| input.consume_key(Modifiers::NONE, key));
    if pressed(ui, Key::Escape) {
        *slot = None;
        ui.memory_mut(|memory| {
            memory.stop_text_input();
            memory.move_focus(FocusDirection::None);
        });
        ui.ctx().request_repaint();
        return;
    }
    let before = field.text.clone();
    field.arrive();
    if pressed(ui, Key::Tab) {
        field.tab(cx.engine, here.as_deref());
    }
    if field.text != before {
        let end = CCursor::new(field.text.chars().count());
        put_cursor(ui, id, CCursorRange::one(end));
    }
    let height = cx.theme.control_height().min(room.height());
    let place = Rect::from_center_size(room.center(), vec2(room.width(), height));
    let builder = UiBuilder::new().max_rect(place).id_salt("path field");
    let name = t!("goto-path");
    let response = ui
        .scope_builder(builder, |ui| {
            TextField::new(id, &name, &mut field.text)
                .without_label()
                .hint(&name)
                .show(ui)
        })
        .inner;
    if response.changed() {
        field.typed.clone_from(&field.text);
        field.turn = 0;
    }
    if std::mem::take(&mut field.is_new) {
        response.request_focus();
        put_cursor(ui, id, CCursorRange::select_all_str(&field.text));
        ui.ctx().request_repaint();
        return;
    }
    // Tab stays in the field.
    ui.memory_mut(|memory| {
        let filter = EventFilter {
            tab: true,
            horizontal_arrows: true,
            ..EventFilter::default()
        };
        memory.set_focus_lock_filter(id, filter);
    });
    field.is_typing = response.has_focus();
    if response.lost_focus() {
        let entered = ui.input(|input| input.key_pressed(Key::Enter));
        if entered && !field.text.trim().is_empty() {
            // It closes when there is such a folder.
            response.request_focus();
            field.is_typing = true;
            out.commands.push(command("browse.edit_path", &field.text));
        } else {
            *slot = None;
        }
        ui.ctx().request_repaint();
    }
}

fn put_cursor(ui: &Ui, id: Id, range: CCursorRange) {
    let mut state = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
    state.cursor.set_char_range(Some(range));
    TextEdit::store_state(ui.ctx(), id, state);
}

/// The menu behind a caret, once its folders are there.
fn inside(ui: &Ui, browser: &mut BrowserState, trail: &[(String, PathBuf)], out: &mut ScreenOut) {
    let slot = &mut browser.parts.path.inside;
    let Some(inside) = slot else { return };
    let Some(up) = trail.iter().position(|(_, path)| *path == inside.folder) else {
        *slot = None;
        return;
    };
    if let Some(inbox) = &inside.asked {
        let folders = match inbox.try_recv() {
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Vec::new(),
            Ok(folders) => folders,
        };
        inside.asked = None;
        let open = up.checked_sub(1).and_then(|up| trail.get(up));
        let entries = folders.into_iter().map(|folder| {
            let name = go::name_of(&folder);
            let is_open = open.is_some_and(|(open, _)| *open == name);
            let folder = go::as_folder(&folder);
            let go = command("places.open", &folder.to_string_lossy());
            MenuEntry::item(go, name).checked(is_open)
        });
        inside.entries = entries.collect();
        inside.is_open = !inside.entries.is_empty();
    }
    let id = Id::unique(("folders in", inside.number));
    let mut menu = Menu::at(ui, id, inside.at, &mut inside.is_open).name(&inside.title);
    if inside.entries.len() > FILTER_FROM {
        menu = menu.filter();
    }
    let chosen = menu.show(&inside.entries).cloned();
    if chosen.is_some() || !inside.is_open {
        *slot = None;
    }
    out.commands.extend(chosen);
}

/// `trail` begins with the open folder. What goes into `used` takes clicks, the rest of the header
/// moves the window.
///
/// The folders from the disk or the server to the one on screen. Those that do not fit are in a menu.
pub(super) fn show(
    ui: &mut Ui,
    cx: &ScreenCx<'_>,
    browser: &mut BrowserState,
    trail: &[(String, PathBuf)],
    room: Rect,
    used: &mut Vec<Rect>,
    out: &mut ScreenOut,
) {
    if browser.parts.path.field.is_some() {
        used.push(room);
        return field(ui, cx, browser, room, out);
    }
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
    let opened = browser.parts.path.inside.as_ref();
    let opened = opened.map(|inside| inside.folder.clone());
    // The caret after a folder, with a menu of what is inside.
    let mut asked = None;
    let mut caret = |ui: &Ui, x: f32, up: usize, used: &mut Vec<Rect>| {
        let Some((name, folder)) = trail.get(up) else {
            return;
        };
        let rect = Rect::from_min_size(pos2(x, room.top()), vec2(BETWEEN, room.height()));
        let response = ui.interact(rect, ui.scope_id().with(("inside", up)), Sense::click());
        let title = t!("goto-folders-in", name = name.as_str());
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &title));
        used.push(rect);
        let is_open = opened.as_ref() == Some(folder);
        let ink = if is_open || response.hovered() || response.has_focus() {
            color.text
        } else {
            color.text_muted
        };
        let shape = if is_open {
            icon::CARET_DOWN
        } else {
            icon::CARET_RIGHT
        };
        shape.paint(ui.painter(), rect.center(), space::S12, ink);
        if response.clicked() {
            let at = pos2(rect.left(), room.bottom() - space::S4);
            asked = Some((!is_open).then(|| (folder.clone(), title, at)));
        }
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
        caret(ui, x, shown.len(), used);
        x += BETWEEN;
    }
    for (up, galley) in shown.into_iter().rev() {
        let width = galley.size().x;
        let rect = Rect::from_min_size(pos2(x, room.top()), vec2(width, room.height()));
        let response = ui.interact(rect, ui.scope_id().with(("folder", up)), Sense::click());
        let name = names.get(up).map_or("", |name| name.as_str());
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
        let ink = if up == 0 || response.hovered() {
            color.text
        } else {
            color.text_secondary
        };
        let top = room.center().y - galley.size().y / 2.0;
        ui.painter()
            .galley_with_override_text_color(pos2(x, top), galley, ink);
        used.push(rect);
        if response.clicked() {
            // The open folder has no other use for a click.
            out.commands.push(if up == 0 {
                Command::new("browse.edit_path")
            } else {
                command("browse.parent", &up.to_string())
            });
        }
        if response.middle_clicked()
            && let Some((_, folder)) = trail.get(up)
        {
            let folder = folder.to_string_lossy();
            out.commands.push(command("browse.open_in_window", &folder));
        }
        x += width;
        if up > 0 {
            caret(ui, x, up, used);
            x += BETWEEN;
        }
    }
    let free = room.right() - x;
    if free > 0.0 {
        let size = vec2(BESIDE.min(free / 2.0), room.height());
        let rect = Rect::from_min_size(pos2(x, room.top()), size);
        let response = ui.interact(rect, ui.scope_id().with("beside the path"), Sense::CLICK);
        let title = t!("cmd-browse-edit-path");
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &title));
        used.push(rect);
        if response.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::Text);
        }
        if response.clicked() {
            out.commands.push(Command::new("browse.edit_path"));
        }
    }
    let state = &mut browser.parts.path;
    match asked {
        Some(Some((folder, title, at))) => {
            state.number += 1;
            state.inside = Some(Inside {
                asked: list(cx.engine, folder.clone(), |folder| folder),
                folder,
                title,
                at,
                number: state.number,
                is_open: false,
                entries: Vec::new(),
            });
            // The answer comes in a later pass.
            return;
        }
        Some(None) => state.inside = None,
        None => {}
    }
    inside(ui, browser, trail, out);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(typed: &str, names: &[&str]) -> Field {
        let name = |name: &&str| Name {
            shown: (*name).to_owned(),
            written: name.replace(' ', "%20"),
        };
        let mut field = Field {
            text: typed.into(),
            typed: typed.into(),
            ..Field::default()
        };
        let above = field.parts().0.to_owned();
        field.known = Some((above, names.iter().map(name).collect()));
        field
    }

    #[test]
    fn tab_writes_the_folders_one_after_the_other() {
        let mut one = field("/home/ph", &["Music", "Photos", "phone"]);
        for expected in ["/home/Photos", "/home/phone", "/home/Photos"] {
            one.complete();
            assert_eq!(one.text, expected);
        }
        let mut one = field("sftp://host/a b", &["a b c"]);
        one.complete();
        assert_eq!(one.text, "sftp://host/a%20b%20c/");
        // Its folders are not known yet.
        one.complete();
        assert_eq!(one.text, "sftp://host/a%20b%20c/");
        let mut one = field("/home/x", &["Music"]);
        one.complete();
        assert_eq!(one.text, "/home/x");
    }
}
