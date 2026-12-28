//! The field that narrows the folder, the choice of kinds, and the bar about subfolders.

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::Arc;

use egui::{Align, FocusDirection, Id, Key, Layout, Modifiers, Rect, Ui, UiBuilder, pos2, vec2};
use fm_core::{EntryFlags, GridSource as _, MediaKind, SetSnapshot, StoreView};
use fm_engine::{FolderView, Kinds};
use fm_ui::grid::Selection;
use fm_ui::theme::{TextRole, icon, space};
use fm_ui::widgets::{Button, IconButton, SearchField, Segments, Text};
use fm_ui::{TextId, t, text_id};

use super::{BrowserState, is_listing};
use crate::browser;
use crate::commands::{
    Command, CommandCx, CommandDef, CommandState, Contexts, MenuPath, Outcome, Repeat, StateCx,
    menus,
};
use crate::redraw::Dirty;
use crate::screen::{ScreenCx, ScreenOut};

const fn command(
    name: &'static str,
    menu: Option<MenuPath>,
    run: fn(&mut CommandCx<'_>) -> Outcome,
    state: fn(&StateCx<'_>) -> CommandState,
) -> CommandDef {
    CommandDef {
        name,
        contexts: Contexts::BROWSER,
        repeat: Repeat::Ignored,
        menu,
        palette: true,
        run,
        state,
    }
}

const VIEW: Option<MenuPath> = Some(MenuPath {
    path: &[menus::VIEW],
    group: 7,
});

pub(crate) const COMMANDS: &[CommandDef] = &[
    // With a text it narrows the folder to it, and with an empty one it shows everything again.
    command("browse.filter", VIEW, open, |_| CommandState::Enabled),
    // With a word of `GROUPS`, or `all`.
    command("browse.filter_kind", None, choose_kind, |_| {
        CommandState::Enabled
    }),
    command("browse.subfolders", VIEW, subfolders, |cx| {
        CommandState::Checked(cx.window.browser.view.subfolders)
    }),
];

/// The choices of the row with their words for a key file.
const GROUPS: [(&str, TextId, &[MediaKind]); 6] = [
    ("pictures", text_id!("filter-pictures"), &[MediaKind::Image]),
    ("videos", text_id!("filter-videos"), &[MediaKind::Video]),
    ("audio", text_id!("filter-audio"), &[MediaKind::Audio]),
    (
        "models",
        text_id!("filter-models"),
        &[MediaKind::Model, MediaKind::Splat],
    ),
    (
        "documents",
        text_id!("filter-documents"),
        &[MediaKind::Document],
    ),
    (
        "other",
        text_id!("filter-other"),
        &[MediaKind::Archive, MediaKind::Other],
    ),
];

/// Of one of the lines above the grid, in points.
const LINE: f32 = 40.0;
const FIELD: f32 = 320.0;

#[derive(Default)]
pub(crate) struct State {
    /// The folder whose filter the user has opened.
    open_in: Option<PathBuf>,
    wants_focus: bool,
    /// The field had the focus in the last pass.
    is_typing: bool,
    /// What was chosen before the folder was narrowed.
    before: Option<Selection>,
    tally: RefCell<Option<Tally>>,
}

/// What a folder has, whether the filter shows it or not.
struct Tally {
    store: Arc<dyn StoreView>,
    with_hidden: bool,
    /// By [`MediaKind`].
    kinds: [usize; MediaKind::Other as usize + 1],
    /// Hidden items that are left out.
    hidden: usize,
}

impl Tally {
    fn new(set: &SetSnapshot, with_hidden: bool) -> Self {
        let mut tally = Self {
            store: Arc::clone(&set.store),
            with_hidden,
            kinds: Default::default(),
            hidden: 0,
        };
        for row in (0..set.rank.len() as u32).filter_map(|slot| set.store.row(slot)) {
            if row.flags.contains(EntryFlags::DELETED) {
                continue;
            }
            if !with_hidden && row.flags.contains(EntryFlags::HIDDEN) {
                tally.hidden += 1;
            } else {
                tally.kinds[row.kind as usize] += 1;
            }
        }
        tally
    }

    fn count(&self, kinds: &[MediaKind]) -> usize {
        kinds.iter().map(|kind| self.kinds[*kind as usize]).sum()
    }
}

/// Counts again only when the folder has changed.
fn tally<T>(browser: &BrowserState, set: &SetSnapshot, read: impl FnOnce(&Tally) -> T) -> T {
    let with_hidden = browser.view.hidden;
    let mut tally = browser.parts.filter.tally.borrow_mut();
    let known = tally
        .take()
        .filter(|known| Arc::ptr_eq(&known.store, &set.store) && known.with_hidden == with_hidden);
    read(tally.insert(known.unwrap_or_else(|| Tally::new(set, with_hidden))))
}

/// Items that are left out because they are hidden.
pub(super) fn hidden(browser: &BrowserState, set: &SetSnapshot) -> usize {
    tally(browser, set, |tally| tally.hidden)
}

fn narrows(view: &FolderView) -> bool {
    !view.filter.is_empty() || !view.kinds.is_empty()
}

pub(super) fn is_narrowed(browser: &BrowserState) -> bool {
    narrows(&browser.view)
}

/// Whether the field and the kinds are there.
fn has_field(browser: &BrowserState) -> bool {
    let open_in = &browser.parts.filter.open_in;
    let is_open = open_in.is_some() && *open_in == browser.folder;
    browser.trouble.is_none() && (is_open || is_narrowed(browser))
}

fn has_bar(browser: &BrowserState) -> bool {
    browser.trouble.is_none() && browser.view.subfolders
}

/// Between the header and the grid, in points. 0 when it is closed.
pub(super) fn height(browser: &BrowserState) -> f32 {
    let lines = 2 * u8::from(has_field(browser)) + u8::from(has_bar(browser));
    f32::from(lines) * LINE
}

fn change(browser: &mut BrowserState, how: impl FnOnce(&mut FolderView)) {
    if !is_narrowed(browser) {
        browser.parts.filter.before = Some(browser.grid.selection.clone());
    }
    how(&mut browser.view);
}

fn kinds_of(group: &[MediaKind]) -> Kinds {
    let none = Kinds::default();
    group.iter().fold(none, |kinds, kind| kinds.with(*kind))
}

fn open(cx: &mut CommandCx<'_>) -> Outcome {
    if browser::current(cx.window, cx.engine).is_none() {
        return Outcome::Ignored;
    }
    let browser = &mut cx.window.browser;
    if cx.arg == Some("") {
        dismiss(browser);
    } else {
        browser.parts.filter.open_in.clone_from(&browser.folder);
        match cx.arg {
            Some(text) => change(browser, |view| view.filter = text.to_owned()),
            None => browser.parts.filter.wants_focus = true,
        }
    }
    cx.window.dirty |= Dirty::BROWSER;
    Outcome::Done
}

fn choose_kind(cx: &mut CommandCx<'_>) -> Outcome {
    let Some(word) = cx.arg else {
        return open(cx);
    };
    let group = GROUPS.iter().find(|(known, ..)| *known == word);
    if group.is_none() && word != "all" || browser::current(cx.window, cx.engine).is_none() {
        return Outcome::Ignored;
    }
    let browser = &mut cx.window.browser;
    browser.parts.filter.open_in.clone_from(&browser.folder);
    let kinds = group.map(|(.., kinds)| kinds_of(kinds)).unwrap_or_default();
    change(browser, |view| view.kinds = kinds);
    cx.window.dirty |= Dirty::BROWSER;
    Outcome::Done
}

/// Ends the search in the folders below and keeps the files that are there.
const STOP: &str = "stop";

fn subfolders(cx: &mut CommandCx<'_>) -> Outcome {
    let Some(set) = browser::current(cx.window, cx.engine) else {
        return Outcome::Ignored;
    };
    if cx.arg == Some(STOP) {
        cx.engine
            .send(fm_engine::Command::StopListing { set: set.id });
        return Outcome::Done;
    }
    let view = &mut cx.window.browser.view;
    view.subfolders = !view.subfolders;
    cx.window.dirty |= Dirty::BROWSER;
    Outcome::Done
}

/// Change `browser.view`, and the next frame shows it.
pub(super) fn show(
    ui: &mut Ui,
    cx: &ScreenCx<'_>,
    browser: &mut BrowserState,
    area: Rect,
    set: Option<&SetSnapshot>,
    out: &mut ScreenOut,
) {
    let mut line = Rect::from_min_max(
        pos2(area.left() + space::S16, area.top()),
        pos2(area.right() - space::S16, area.top() + LINE),
    );
    if has_field(browser) {
        field(ui, cx, browser, line, set, out);
        line = line.translate(vec2(0.0, LINE));
        if let Some(set) = set {
            kinds(ui, browser, line, set);
        }
        line = line.translate(vec2(0.0, LINE));
    } else {
        browser.parts.filter.is_typing = false;
    }
    if has_bar(browser)
        && let Some(set) = set
    {
        row(ui, line, "subfolders", |ui| {
            let count = tally(browser, set, |tally| tally.count(&[MediaKind::Folder]));
            let text = t!("filter-subfolders", count = count);
            ui.add(Text::new(text).role(TextRole::Secondary));
            let (end, arg) = if is_listing(set) {
                (t!("filter-stop"), Some(STOP.into()))
            } else {
                (t!("filter-close"), None)
            };
            if ui.add(Button::new(&end)).clicked() {
                out.commands.push(Command {
                    arg,
                    ..Command::new("browse.subfolders")
                });
            }
        });
    }
}

fn row<T>(ui: &mut Ui, line: Rect, id: &str, contents: impl FnOnce(&mut Ui) -> T) -> T {
    let builder = UiBuilder::new()
        .max_rect(line)
        .id_salt(id)
        .layout(Layout::left_to_right(Align::Center));
    ui.scope_builder(builder, contents).inner
}

fn field(
    ui: &mut Ui,
    cx: &ScreenCx<'_>,
    browser: &mut BrowserState,
    line: Rect,
    set: Option<&SetSnapshot>,
    out: &mut ScreenOut,
) {
    let id = Id::unique("browser filter");
    let was_typing = std::mem::take(&mut browser.parts.filter.is_typing);
    let pressed =
        |ui: &Ui, key| was_typing && ui.input_mut(|input| input.consume_key(Modifiers::NONE, key));
    // One press takes everything back, also from the field.
    if pressed(ui, Key::Escape) {
        leave(ui);
        dismiss(browser);
        return;
    }
    let to_grid = pressed(ui, Key::ArrowDown);
    let mut text = browser.view.filter.clone();
    let name = t!("filter-name");
    let response = row(ui, line, "filter", |ui| {
        let width = FIELD.min(line.width() - LINE);
        let layout = Layout::left_to_right(Align::Center);
        let field = |ui: &mut Ui| SearchField::new(id, &name, &mut text).show(ui);
        let size = vec2(width, ui.available_height());
        let response = ui.allocate_ui_with_layout(size, layout, field).inner;
        let close = t!("filter-close");
        if ui.add(IconButton::new(icon::X, &close).small()).clicked() {
            out.commands.push(command_with("browse.filter", ""));
        }
        response
    });
    if std::mem::take(&mut browser.parts.filter.wants_focus) {
        response.request_focus();
        ui.ctx().request_repaint();
    }
    // A folder on its way brings a view of its own.
    if response.changed() && browser.pending.is_none() {
        change(browser, |view| view.filter = text);
        browser.parts.filter.open_in.clone_from(&browser.folder);
        ui.ctx().request_repaint();
    }
    let entered = response.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
    if to_grid || entered {
        leave(ui);
        let is_shown = |set: &SetSnapshot| {
            let focus = cx.window.focus;
            focus.is_some_and(|item| set.index_of(item).is_some())
        };
        if !set.is_some_and(is_shown) {
            out.commands.push(command_with("browse.move", "first"));
        }
        return;
    }
    browser.parts.filter.is_typing = response.has_focus();
}

fn command_with(name: &'static str, arg: &str) -> Command {
    super::header::command(name, arg)
}

/// The keys belong to the grid again.
fn leave(ui: &Ui) {
    ui.memory_mut(|memory| {
        memory.stop_text_input();
        memory.move_focus(FocusDirection::None);
    });
    ui.ctx().request_repaint();
}

/// Kinds that the folder does not have are missing.
fn kinds(ui: &mut Ui, browser: &mut BrowserState, line: Rect, set: &SetSnapshot) {
    let chosen = browser.view.kinds;
    let mut names = Vec::new();
    let mut values = Vec::new();
    let mut at = 0;
    tally(browser, set, |tally| {
        let total: usize = tally.kinds.iter().sum();
        names.push(format!("{} {total}", t!("filter-all")));
        values.push(Kinds::default());
        for (_, title, group) in &GROUPS {
            let kinds = kinds_of(group);
            let count = tally.count(group);
            if count > 0 || kinds == chosen {
                if kinds == chosen {
                    at = names.len();
                }
                names.push(format!("{} {count}", title.text()));
                values.push(kinds);
            }
        }
    });
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let name = t!("cmd-browse-filter-kind");
    let reply = row(ui, line, "kinds", |ui| {
        Segments::new(&name, &names, at).show(ui)
    });
    if let Some(kinds) = reply.value.and_then(|index| values.get(index))
        && browser.pending.is_none()
    {
        change(browser, |view| view.kinds = *kinds);
        ui.ctx().request_repaint();
    }
}

/// `38 of 2,014` in place of the count in the status bar.
pub(super) fn count(browser: &BrowserState, set: &SetSnapshot) -> Option<String> {
    is_narrowed(browser).then(|| {
        let total: usize = tally(browser, set, |tally| tally.kinds.iter().sum());
        t!("filter-count", shown = set.len(), total = total)
    })
}

/// Esc. Shows the whole folder again, with what was chosen before.
pub(super) fn dismiss(browser: &mut BrowserState) -> bool {
    if !has_field(browser) {
        return false;
    }
    browser.view.filter.clear();
    browser.view.kinds = Kinds::default();
    let state = &mut browser.parts.filter;
    state.open_in = None;
    if let Some(before) = state.before.take()
        && browser.grid.selection.is_empty()
    {
        browser.grid.selection = before;
    }
    true
}

#[cfg(test)]
mod tests {
    use fm_core::{ItemId, SetId, ViewId};

    use super::*;
    use crate::state::{Mode, WindowState};

    #[test]
    fn esc_shows_the_whole_folder_with_what_was_chosen() {
        let mut window = WindowState::new(ViewId(0), Mode::Browser);
        let browser = &mut window.browser;
        assert!(!dismiss(browser));
        let item = ItemId {
            set: SetId(1),
            slot: 4,
        };
        browser.grid.selection.only(item);
        change(browser, |view| {
            view.kinds = kinds_of(&[MediaKind::Video]);
        });
        change(browser, |view| view.filter = "cat".into());
        assert_eq!(height(browser), 2.0 * LINE);
        // The picture is not among the videos.
        browser.grid.selection.clear();
        assert!(dismiss(browser));
        assert!(!is_narrowed(browser) && height(browser) == 0.0);
        assert!(browser.grid.selection.contains(item));
        assert!(!dismiss(browser));
    }
}
