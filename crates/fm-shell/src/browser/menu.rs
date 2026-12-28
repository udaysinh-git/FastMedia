//! The menu of a file, of several files and of the empty space.
//!
//! A right click only notes its place and runs `window.context_menu`, as the menu key does. The
//! command fills the menu, since only a command sees the whole window with the new selection.

use egui::{Id, Pos2, Rect, Response, Sense, Ui, vec2};
use fm_core::{GridSource as _, MediaKind};
use fm_ui::theme::space;
use fm_ui::widgets::{Menu, MenuEntry};
use fm_ui::{t, text};

use super::header::{self, KEYS};
use super::{BrowserState, current};
use crate::commands::{
    self, Command, CommandCx, CommandDef, CommandState, Contexts, NOT_YET, Outcome, Repeat,
    StateCx, external, title_id,
};
use crate::input::Keymap;
use crate::places::pinned;
use crate::redraw::Dirty;
use crate::screen::ScreenOut;

const NAME: &str = "window.context_menu";

pub(crate) const COMMANDS: &[CommandDef] = &[CommandDef {
    name: NAME,
    contexts: Contexts::BROWSER,
    repeat: Repeat::Ignored,
    menu: None,
    palette: true,
    run: open,
    state: |_| CommandState::Enabled,
}];

#[derive(Default)]
pub(crate) struct State {
    /// Of a right click whose command has not run yet.
    clicked: Option<Pos2>,
    is_open: bool,
    at: Pos2,
    /// Counts the menus. egui would take the click that opens the next one for a click beside the
    /// one before.
    number: u64,
    entries: Vec<MenuEntry<Command>>,
}

/// `grid` is the whole grid. The right click has chosen the item under the pointer before, or
/// nothing beside the items.
pub(super) fn show(ui: &Ui, browser: &mut BrowserState, grid: &Response, out: &mut ScreenOut) {
    let state = &mut browser.parts.menu;
    if grid.secondary_clicked() {
        state.clicked = grid.interact_pointer_pos();
        state.is_open = false;
        out.commands.push(Command::new(NAME));
    }
    if !state.is_open {
        return;
    }
    let id = Id::unique(("browser menu", state.number));
    let menu = Menu::at(ui, id, state.at, &mut state.is_open);
    let chosen = menu
        .name(&t!("cmd-window-context-menu"))
        .show(&state.entries);
    out.commands.extend(chosen.cloned());
}

/// For a folder without items, which has a page in place of the grid.
pub(super) fn show_on_page(ui: &Ui, browser: &mut BrowserState, area: Rect, out: &mut ScreenOut) {
    let page = ui.interact(area, ui.scope_id().with("empty page"), Sense::CLICK);
    show(ui, browser, &page, out);
}

fn open(cx: &mut CommandCx<'_>) -> Outcome {
    let clicked = cx.window.browser.parts.menu.clicked.take();
    let set = current(cx.window, cx.engine);
    let (Some(set), Some(area)) = (set, cx.window.browser.area) else {
        return Outcome::Ignored;
    };
    let grid = &mut cx.window.browser.grid;
    let chosen = grid.selection.len();
    let kind = cx.window.focus.and_then(|item| Some(set.row(item)?.kind));
    let index = cx.window.focus.and_then(|item| set.index_of(item));
    let at = match (clicked, index) {
        (Some(at), _) => at,
        (None, Some(index)) if chosen > 0 => {
            grid.reveal(index);
            let edge = grid.layout().edge;
            grid.frame(area, index, [edge, edge], cx.scale).center()
        }
        (None, _) => area.left_top() + vec2(space::S16, space::S16),
    };
    let look = StateCx {
        engine: cx.engine,
        window: cx.window,
    };
    let entries = if chosen > 0 {
        of_items(&look, chosen, kind)
    } else {
        of_folder(&look)
    };
    let state = &mut cx.window.browser.parts.menu;
    state.entries = entries;
    state.at = at;
    state.number += 1;
    state.is_open = true;
    cx.window.dirty |= Dirty::BROWSER | Dirty::CHROME;
    Outcome::Done
}

/// Commands of other files are found by name. They are disabled until they are built.
fn of_items(cx: &StateCx<'_>, chosen: usize, kind: Option<MediaKind>) -> Vec<MenuEntry<Command>> {
    let entry = |name| entry(cx, Command::new(name), None);
    let one = chosen == 1;
    let mut entries = vec![entry("browse.open")];
    if one && kind == Some(MediaKind::Folder) {
        entries.push(entry("browse.open_in_window"));
    }
    if one && kind == Some(MediaKind::Folder) {
        let (command, title) = pinned::entry(cx);
        entries.push(MenuEntry::item(command, title));
    }
    if !one || external::is_openable(kind) {
        entries.push(entry("files.open_external"));
    }
    if one && external::is_openable(kind) {
        entries.push(entry("files.open_with"));
    }
    entries.extend([
        entry("files.reveal"),
        MenuEntry::Line,
        entry("files.cut"),
        entry("files.copy"),
        entry("files.copy_path"),
        entry("files.copy_to"),
        entry("files.move_to"),
        entry("files.save_copy"),
        entry("files.keep_offline"),
        entry("files.drop_offline"),
        entry("files.share"),
        MenuEntry::Line,
    ]);
    if one {
        entries.push(entry("files.rename"));
    } else {
        entries.push(entry("files.new_folder_with"));
    }
    entries.extend([
        entry("files.trash"),
        MenuEntry::Line,
        entry("browse.properties"),
    ]);
    if one && kind == Some(MediaKind::Folder) {
        entries.push(entry("files.folder_size"));
    }
    entries
}

fn of_folder(cx: &StateCx<'_>) -> Vec<MenuEntry<Command>> {
    let entry = |name, title| entry(cx, Command::new(name), title);
    let key = cx.window.browser.view.sort.key;
    let mut sort: Vec<_> = KEYS
        .iter()
        .map(|(known, word, title)| {
            let command = header::command("browse.sort", word);
            MenuEntry::item(command, title.text()).checked(key == *known)
        })
        .collect();
    sort.extend([
        MenuEntry::Line,
        entry("browse.descending", None),
        entry("browse.folders_first", None),
    ]);
    let (pin, pin_title) = pinned::entry(cx);
    vec![
        entry("files.paste", None),
        entry("files.new_folder", None),
        MenuEntry::Line,
        MenuEntry::SubMenu {
            title: t!("menu-sort"),
            entries: sort,
        },
        entry("browse.hidden_files", None),
        entry("browse.reload", Some(t!("menu-refresh"))),
        MenuEntry::Line,
        entry("browse.select_all", None),
        MenuEntry::item(pin, pin_title),
        entry("files.reveal", Some(t!("menu-folder-reveal"))),
        entry("files.folder_size", None),
    ]
}

fn entry(cx: &StateCx<'_>, command: Command, title: Option<String>) -> MenuEntry<Command> {
    let name = command.id.0;
    let state = commands::find(name).map(|def| (def.state)(cx));
    let title = title.unwrap_or_else(|| text::format(&title_id(name), &[]));
    let key = key_of(&command);
    let entry = MenuEntry::item(command, title);
    let entry = match key {
        Some(key) => entry.key(key),
        None => entry,
    };
    match state {
        Some(CommandState::Enabled) => entry,
        Some(CommandState::Checked(checked)) => entry.checked(checked),
        // The row keeps its key.
        None | Some(CommandState::Disabled(NOT_YET)) => entry.disabled(""),
        Some(CommandState::Disabled(external::REMOTE)) => entry.disabled(t!("menu-remote")),
        Some(CommandState::Disabled(external::MANY)) => entry.disabled(t!("menu-many")),
        Some(CommandState::Disabled(reason)) => entry.disabled(reason.text()),
    }
}

/// The key in the browser. The viewer has other keys for some of the same commands.
fn key_of(command: &Command) -> Option<String> {
    let keymap = Keymap::current();
    let contexts = Contexts::BROWSER | Contexts::EVERYWHERE;
    let mut keys = keymap.keys_of(command).filter(|key| {
        let found = keymap.find(contexts, &[*key]);
        found.iter().any(|bound| bound.command == *command)
    });
    keys.next().map(|key| key.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::tests::Bench;
    use crate::state::Mode;

    #[test]
    fn every_entry_is_a_command_and_no_line_stands_alone() {
        let bench = Bench::new(Mode::Browser);
        let cx = StateCx {
            engine: &bench.engine,
            window: &bench.window,
        };
        for entries in [
            of_items(&cx, 1, Some(MediaKind::Image)),
            of_items(&cx, 1, Some(MediaKind::Folder)),
            of_items(&cx, 3, Some(MediaKind::Image)),
            of_folder(&cx),
        ] {
            assert!(entries.first() != Some(&MenuEntry::Line));
            assert!(entries.last() != Some(&MenuEntry::Line));
            for pair in entries.windows(2) {
                assert!(pair != [MenuEntry::Line, MenuEntry::Line]);
            }
            for entry in &entries {
                if let MenuEntry::Item(item) = entry {
                    let name = item.action.id.0;
                    assert!(commands::find(name).is_some(), "{name}");
                }
            }
        }
    }

    #[test]
    fn the_keys_are_those_of_the_browser() {
        let key = |name| key_of(&Command::new(name));
        assert_eq!(key("files.copy_to").as_deref(), Some("F8"));
        assert_eq!(key("files.move_to").as_deref(), Some("F7"));
        assert_eq!(key("files.open_with"), None);
    }

    #[test]
    fn without_a_folder_there_is_no_menu() {
        let mut bench = Bench::new(Mode::Browser);
        assert_eq!(bench.run(&Command::new(NAME)), Outcome::Ignored);
        assert!(!bench.window.browser.parts.menu.is_open);
    }
}
