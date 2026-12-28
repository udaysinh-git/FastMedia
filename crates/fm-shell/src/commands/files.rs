//! Trash, rename and new folders.

use fm_core::{GridSource as _, ItemId, Location, MediaKind, PlaceId, SetSnapshot, VPath};
use fm_engine::{FileOp, is_valid_name};
use fm_ui::grid::Rename;
use fm_ui::{TextId, t, text_id};

use super::{Command, CommandCx, CommandDef, CommandState, Contexts, Outcome, Repeat, StateCx};
use crate::args::remote_url;
use crate::browser;
use crate::files::confirm::{self, AGREED, Question};
use crate::files::{done, history, send};
use crate::redraw::Dirty;
use crate::state::Mode;

/// Also for the file in the viewer.
const BOTH: Contexts = Contexts::BROWSER.union(Contexts::VIEWER);
pub(super) const NOT_HERE: TextId = text_id!("files-not-here");
const NOTHING_AGAIN: TextId = text_id!("trash-nothing-again");

pub(super) const fn command(
    name: &'static str,
    contexts: Contexts,
    run: fn(&mut CommandCx<'_>) -> Outcome,
    state: fn(&StateCx<'_>) -> CommandState,
) -> CommandDef {
    CommandDef {
        name,
        contexts,
        repeat: Repeat::Ignored,
        menu: None,
        palette: true,
        run,
        state,
    }
}

pub(super) fn enabled(_: &StateCx<'_>) -> CommandState {
    CommandState::Enabled
}

pub const COMMANDS: &[CommandDef] = &[
    command("files.trash", BOTH, trash, enabled),
    command("files.delete", BOTH, delete, enabled),
    command("files.rename", BOTH, rename, enabled),
    // From the field in the grid, with `keep`, `next` or `drop`: `GridState::rename` has the name.
    command("files.rename_to", Contexts::BROWSER, rename_to, enabled),
    command(
        "files.new_folder",
        Contexts::BROWSER,
        |cx| new_folder(cx, Vec::new()),
        has_folder,
    ),
    // The selection goes into it.
    command(
        "files.new_folder_with",
        Contexts::BROWSER,
        |cx| match chosen(cx) {
            Ok(items) => new_folder(cx, items),
            Err(outcome) => outcome,
        },
        has_folder,
    ),
    command("files.undo", BOTH, undo, enabled),
];

pub(super) fn undo(cx: &mut CommandCx<'_>) -> Outcome {
    send(cx.window, cx.engine, FileOp::Undo);
    Outcome::Done
}

pub(super) fn redo(cx: &mut CommandCx<'_>) -> Outcome {
    match history::redo() {
        Some(op) => remove(cx, op),
        None => Outcome::Ignored,
    }
}

pub(super) fn can_redo(_: &StateCx<'_>) -> CommandState {
    if history::has_redo() {
        CommandState::Enabled
    } else {
        CommandState::Disabled(NOTHING_AGAIN)
    }
}

/// The selection of the grid, or the file in the viewer.
pub(super) fn chosen(cx: &CommandCx<'_>) -> Result<Vec<Location>, Outcome> {
    let set = done::shown(cx.window, cx.engine).ok_or(Outcome::Ignored)?;
    let items: Vec<ItemId> = if cx.window.mode == Mode::Browser {
        cx.window.browser.grid.selection.items().collect()
    } else {
        cx.window.focus.into_iter().collect()
    };
    let items = items.into_iter();
    let items: Vec<_> = items
        .filter_map(|item| set.store.location(item.slot))
        .collect();
    if items.is_empty() {
        return Err(Outcome::Ignored);
    }
    if !items.iter().all(is_here) {
        return Err(Outcome::Refused(NOT_HERE));
    }
    Ok(items)
}

fn is_here(item: &Location) -> bool {
    item.place == PlaceId::LOCAL && item.member.is_none() && item.path.as_local().is_some()
}

fn trash(cx: &mut CommandCx<'_>) -> Outcome {
    if cx.arg == Some(AGREED) {
        return after_question(cx);
    }
    let items = match chosen(cx) {
        Ok(items) => items,
        Err(outcome) => return outcome,
    };
    if cx.window.settings.files.confirm_trash {
        confirm::ask(cx.window, Question::Trash(items));
        return Outcome::Done;
    }
    remove(cx, FileOp::Trash { items })
}

/// Only asks. The dialog runs it again when the user has agreed.
fn delete(cx: &mut CommandCx<'_>) -> Outcome {
    if cx.arg == Some(AGREED) {
        return after_question(cx);
    }
    match chosen(cx) {
        Ok(items) => {
            let no_trash = false;
            confirm::ask(cx.window, Question::Delete { items, no_trash });
            Outcome::Done
        }
        Err(outcome) => outcome,
    }
}

fn after_question(cx: &mut CommandCx<'_>) -> Outcome {
    match confirm::agreed(cx.window) {
        Some(op @ (FileOp::Trash { .. } | FileOp::Delete { .. })) => remove(cx, op),
        Some(op) => {
            send(cx.window, cx.engine, op);
            Outcome::Done
        }
        None => Outcome::Ignored,
    }
}

fn remove(cx: &mut CommandCx<'_>, op: FileOp) -> Outcome {
    if !done::remove(cx.window, cx.engine, op) {
        // It was the last one.
        cx.commands.push(Command::new("view.browser"));
    }
    Outcome::Done
}

/// In the grid the name becomes a field, and the viewer opens a dialog.
fn rename(cx: &mut CommandCx<'_>) -> Outcome {
    if cx.arg == Some(AGREED) {
        return after_question(cx);
    }
    let Some(set) = done::shown(cx.window, cx.engine) else {
        return Outcome::Ignored;
    };
    let in_browser = cx.window.mode == Mode::Browser;
    let selection = &cx.window.browser.grid.selection;
    let focus = cx.window.focus;
    let item = if in_browser {
        focus
            .filter(|item| selection.contains(*item))
            .or_else(|| selection.items().next())
    } else {
        focus
    };
    let Some((item, at)) = item.and_then(|item| Some((item, set.store.location(item.slot)?)))
    else {
        return Outcome::Ignored;
    };
    if !is_here(&at) {
        return Outcome::Refused(NOT_HERE);
    }
    if in_browser {
        begin(cx, &set, item);
    } else {
        let text = done::name_of(&at);
        let question = Question::Rename {
            item: at,
            text,
            error: None,
        };
        confirm::ask(cx.window, question);
    }
    Outcome::Done
}

/// Opens the field below a cell.
fn begin(cx: &mut CommandCx<'_>, set: &SetSnapshot, item: ItemId) {
    let (Some(row), Some(index)) = (set.row(item), set.index_of(item)) else {
        return;
    };
    let window = &mut *cx.window;
    window.browser.moved();
    window.focus = Some(item);
    let grid = &mut window.browser.grid;
    grid.selection.only(item);
    grid.reveal(index);
    let is_folder = row.kind == MediaKind::Folder;
    grid.rename = Some(Rename::new(item, row.name, is_folder));
    window.dirty |= Dirty::BROWSER;
}

fn rename_to(cx: &mut CommandCx<'_>) -> Outcome {
    let Some(field) = cx.window.browser.grid.rename.take() else {
        return Outcome::Ignored;
    };
    cx.window.dirty |= Dirty::BROWSER;
    if !matches!(cx.arg, Some("keep" | "next")) {
        return Outcome::Done;
    }
    let Some(set) = browser::current(cx.window, cx.engine) else {
        return Outcome::Done;
    };
    let (Some(row), Some(item)) = (set.row(field.item), set.store.location(field.item.slot)) else {
        return Outcome::Done;
    };
    let name = field.text.trim().to_owned();
    if name != row.name {
        // The engine looks at the disk, which can have more than the grid.
        let error = if !is_valid_name(&name) {
            Some(t!("rename-wrong"))
        } else if exists(&set, field.item, &item, &name) {
            Some(t!("rename-exists", name = name.as_str()))
        } else {
            None
        };
        if let Some(error) = error {
            cx.window.browser.grid.rename = Some(field.refused(error));
            return Outcome::Done;
        }
        send(cx.window, cx.engine, FileOp::Rename { item, name });
    }
    if cx.arg == Some("next")
        && let Some(index) = set.index_of(field.item)
        && let Some(next) = set.item_at(index + 1)
    {
        begin(cx, &set, next);
    }
    Outcome::Done
}

/// Whether the folder of `at` shows another file with this name.
fn exists(set: &SetSnapshot, item: ItemId, at: &Location, name: &str) -> bool {
    let Some(wanted) = at.path.as_local().map(|path| path.with_file_name(name)) else {
        return false;
    };
    let mut items = (0..set.len()).filter_map(|index| set.item_at(index));
    items.any(|other| {
        other != item
            && set.row(other).is_some_and(|row| row.name == name)
            && set
                .store
                .location(other.slot)
                .is_some_and(|other| other.path.as_local() == Some(&wanted))
    })
}

/// A folder on this computer is open.
pub(super) fn has_folder(cx: &StateCx<'_>) -> CommandState {
    match cx.window.browser.folder() {
        Some(folder) if remote_url(folder).is_none() => CommandState::Enabled,
        _ => CommandState::Disabled(NOT_HERE),
    }
}

fn new_folder(cx: &mut CommandCx<'_>, items: Vec<Location>) -> Outcome {
    let Some(folder) = cx.window.browser.folder() else {
        return Outcome::Ignored;
    };
    let parent = Location {
        place: PlaceId::LOCAL,
        path: VPath::local(folder),
        member: None,
    };
    let name = t!("new-folder-name");
    let op = FileOp::NewFolder {
        parent,
        name,
        items,
    };
    send(cx.window, cx.engine, op);
    Outcome::Done
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::parse;
    use crate::commands::tests::Bench;

    #[test]
    fn nothing_is_deleted_for_good_without_an_answer() {
        let mut bench = Bench::new(Mode::Browser);
        let agreed = parse("files.delete agreed").unwrap();
        assert_eq!(bench.run(&agreed), Outcome::Ignored);
        let items = vec![Location {
            place: PlaceId::LOCAL,
            path: VPath::local("nowhere/a.jpg"),
            member: None,
        }];
        let no_trash = false;
        confirm::ask(&mut bench.window, Question::Delete { items, no_trash });
        assert!(bench.window.files.asks());
        assert_eq!(bench.run(&agreed), Outcome::Ignored);
        assert!(bench.window.files.asks());
    }

    #[test]
    fn a_folder_on_a_server_gets_no_new_folder() {
        let mut bench = Bench::new(Mode::Browser);
        let new = Command::new("files.new_folder");
        assert_eq!(bench.run(&new), Outcome::Refused(NOT_HERE));
    }
}
