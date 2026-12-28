//! What the user hears when an operation has ended, with a button to undo it, and where the focus
//! goes.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use fm_core::{
    Cause, GridSource as _, ItemId, Location, MediaKind, PlaceId, SetSnapshot, VPath, VfsError,
    VfsErrorKind,
};
use fm_engine::{Engine, Event, FileOp, FileReport, Transfer};
use fm_platform::clipboard;
use fm_ui::grid::Rename;
use fm_ui::t;
use fm_ui::widgets::Notice;

use super::confirm::{self, Question};
use super::send;
use crate::args::remote_url;
use crate::browser;
use crate::commands::Command;
use crate::files;
use crate::places;
use crate::redraw::Dirty;
use crate::state::{Mode, WindowState};

/// Only the last operation can be undone, so its notice replaces the one before.
const TOPIC: &str = "files";
/// How long the listing may take to show a new file.
const LISTING: Duration = Duration::from_secs(10);

#[derive(Default)]
pub(super) struct State {
    /// The viewer went from the first to the second when it sent the first to the trash.
    left: Option<(ItemId, ItemId)>,
    wanted: Option<Wanted>,
}

/// New files that get the focus as soon as the folder shows them.
struct Wanted {
    files: Vec<Location>,
    /// The name becomes a field.
    rename: bool,
    /// Only while this one still has the focus. The user may have moved on.
    instead_of: Option<ItemId>,
    until: Instant,
}

/// The set that the window shows.
pub(crate) fn shown(window: &WindowState, engine: &Engine) -> Option<std::sync::Arc<SetSnapshot>> {
    if window.mode == Mode::Browser {
        return browser::current(window, engine);
    }
    engine.snapshot(window.set?)
}

pub(crate) fn name_of(item: &Location) -> String {
    if item.place != PlaceId::LOCAL {
        let name = item.path.as_bytes().rsplit(|byte| *byte == b'/').next();
        return String::from_utf8_lossy(name.unwrap_or_default()).into_owned();
    }
    let path = item.path.as_local();
    let name = path.and_then(|path| path.file_name());
    name.unwrap_or_default().to_string_lossy().into_owned()
}

/// The folder that the browser shows. `None` for a server that was not reached yet.
pub(crate) fn folder(window: &WindowState, engine: &Engine) -> Option<Location> {
    let folder = window.browser.folder()?;
    match remote_url(folder) {
        Some(url) => engine.servers().at(url),
        None => Some(Location {
            place: PlaceId::LOCAL,
            path: VPath::local(folder),
            member: None,
        }),
    }
}

pub(crate) fn is_right_in(item: &Location, folder: &Location) -> bool {
    if item.place != folder.place {
        return false;
    }
    if let (Some(item), Some(folder)) = (item.path.as_local(), folder.path.as_local()) {
        return item.parent() == Some(folder);
    }
    let (item, folder) = (item.path.as_bytes(), folder.path.as_bytes());
    let end = item.iter().rposition(|byte| *byte == b'/').unwrap_or(0);
    item[..end] == *folder.strip_suffix(b"/").unwrap_or(folder)
}

/// Sends an operation. Files can go away with it, to the trash, for good or to another folder. The viewer goes on to the next file at once, which also
/// ends a film that would hold its file. Returns false when it has no other file to show.
pub(crate) fn remove(window: &mut WindowState, engine: &Engine, op: FileOp) -> bool {
    let (FileOp::Trash { items }
    | FileOp::Delete { items }
    | FileOp::Transfer {
        items,
        how: Transfer::Move,
        ..
    }) = &op
    else {
        send(window, engine, op);
        return true;
    };
    let mut goes_on = true;
    window.files.parts.done.left = None;
    if window.mode != Mode::Browser
        && let (Some(old), Some(set)) = (window.focus, shown(window, engine))
    {
        match next(&set, old, items, false) {
            Some(new) => {
                window.files.parts.done.left = Some((old, new));
                window.focus = Some(new);
                window.dirty |= Dirty::CHROME | Dirty::MEDIA;
            }
            None => goes_on = false,
        }
    }
    send(window, engine, op);
    goes_on
}

/// The item that gets the focus when `gone` are not there any more: the one after `focus`, or else
/// the one before.
fn next(set: &SetSnapshot, focus: ItemId, gone: &[Location], folders: bool) -> Option<ItemId> {
    let gone: HashSet<&Location> = gone.iter().collect();
    let stays = |index: usize| {
        let item = set.item_at(index)?;
        let is_shown = folders || set.row(item)?.kind != MediaKind::Folder;
        let is_gone = gone.contains(&set.store.location(item.slot)?);
        (is_shown && !is_gone).then_some(item)
    };
    let at = set.index_of(focus)?;
    let mut after = (at..set.len()).filter_map(stays);
    after
        .next()
        .or_else(|| (0..at).rev().filter_map(stays).next())
}

/// Every operation ends here, also one that has failed or was stopped.
pub(super) fn done(window: &mut WindowState, engine: &Engine, report: &FileReport) {
    window.dirty |= Dirty::CHROME | Dirty::BROWSER;
    match &report.op {
        FileOp::Trash { .. } | FileOp::Delete { .. } => removed(window, engine, report),
        FileOp::Rename { item, name } => renamed(window, engine, report, item, name),
        FileOp::NewFolder { .. } => {
            if report.created.is_empty() {
                fail(window, t!("new-folder-failed"), report);
                return;
            }
            if !report.failed.is_empty() {
                let count = report.failed.len();
                fail(window, t!("transfer-failed", count = count), report);
            }
            want(window, engine, report.created.clone(), true, None);
        }
        FileOp::KeepOffline { folder } => {
            let name = name_of(folder);
            if report.cancelled {
                say(window, t!("offline-stopped", name = name));
            } else if report.failed.is_empty() {
                let count = report.created.len();
                say(window, t!("offline-done", name = name, count = count));
            } else {
                let count = report.failed.len();
                fail(
                    window,
                    t!("offline-failed", name = name, count = count),
                    report,
                );
            }
        }
        FileOp::Undo => undone(window, engine, report),
        FileOp::Transfer { to, how, .. } => transferred(window, engine, report, to, *how),
        _ => {}
    }
}

fn transferred(
    window: &mut WindowState,
    engine: &Engine,
    report: &FileReport,
    to: &Location,
    how: Transfer,
) {
    let left = match how {
        Transfer::Copy => None,
        Transfer::Move => window.files.parts.done.left.take(),
    };
    let new: Vec<_> = match how {
        Transfer::Copy => report.created.clone(),
        Transfer::Move => report.moved.iter().map(|(_, now)| now.clone()).collect(),
    };
    let count = new.len();
    if window.mode == Mode::Browser {
        if folder(window, engine).as_ref() == Some(to) {
            want(window, engine, new, false, None);
        } else if how == Transfer::Move {
            let gone: Vec<_> = report.moved.iter().map(|(old, _)| old.clone()).collect();
            leave(window, engine, &gone);
        }
    } else if let Some((old, new)) = left
        && count == 0
        && window.focus == Some(new)
    {
        window.focus = Some(old);
        window.dirty |= Dirty::MEDIA;
    }
    if report.moved.iter().any(|(old, _)| files::is_cut(old)) {
        clear_cut(window);
    }
    let mut text = match how {
        _ if count == 0 => String::new(),
        Transfer::Copy => t!("transfer-copied", count = count),
        Transfer::Move => t!("transfer-moved", count = count),
    };
    let mut add = |more: String| {
        if !text.is_empty() {
            text.push_str(". ");
        }
        text.push_str(&more);
    };
    if report.paused {
        add(t!("transfer-paused"));
    } else if report.cancelled {
        add(t!("transfer-cancelled"));
    }
    if let Some((_, error)) = report.failed.first() {
        let failed = t!("transfer-failed", count = report.failed.len());
        add(match error.kind {
            VfsErrorKind::NameNotAllowed => t!("transfer-inside-itself"),
            _ => with_reason(failed, error),
        });
    }
    if text.is_empty() {
        return;
    }
    if report.can_undo {
        offer_undo(window, text);
    } else {
        say(window, text);
    }
}

/// Files that were cut can be pasted once.
fn clear_cut(window: &mut WindowState) {
    files::look_at_clipboard(window);
    if files::has_cut() {
        files::set_cut(Vec::new());
        if let Err(error) = clipboard::clear() {
            tracing::debug!(%error, "cannot empty the clipboard");
        }
    }
}

fn removed(window: &mut WindowState, engine: &Engine, report: &FileReport) {
    let left = window.files.parts.done.left.take();
    if window.mode == Mode::Browser {
        leave(window, engine, &report.gone);
    } else if let Some((old, new)) = left
        && report.gone.is_empty()
        && window.focus == Some(new)
    {
        window.focus = Some(old);
        window.dirty |= Dirty::MEDIA;
    }
    let to_trash = matches!(report.op, FileOp::Trash { .. });
    let count = report.gone.len();
    if count > 0 && to_trash {
        offer_undo(window, t!("trash-done", count = count));
    } else if count > 0 {
        say(window, t!("trash-deleted", count = count));
    }
    let has_no_trash = |kind: &VfsErrorKind| to_trash && matches!(kind, VfsErrorKind::Unsupported);
    let failed = report.failed.iter();
    let (no_trash, failed): (Vec<_>, Vec<_>) =
        failed.partition(|(_, error)| has_no_trash(&error.kind));
    if let Some((_, error)) = failed.first() {
        let text = t!("trash-failed", count = failed.len());
        window.viewer.say(Notice::new(with_reason(text, error)));
    }
    if !no_trash.is_empty() {
        let items = no_trash.into_iter().map(|(item, _)| item.clone());
        let question = Question::Delete {
            items: items.collect(),
            no_trash: true,
        };
        confirm::ask(window, question);
    }
}

/// The grid goes on to the next item.
fn leave(window: &mut WindowState, engine: &Engine, gone: &[Location]) {
    let (Some(set), Some(focus)) = (browser::current(window, engine), window.focus) else {
        return;
    };
    let Some(item) = next(&set, focus, gone, true) else {
        return;
    };
    let grid = &mut window.browser.grid;
    if item != focus {
        window.focus = Some(item);
        grid.selection.only(item);
    }
    if let Some(index) = set.index_of(item) {
        grid.reveal(index);
    }
}

fn renamed(
    window: &mut WindowState,
    engine: &Engine,
    report: &FileReport,
    item: &Location,
    name: &str,
) {
    let set = shown(window, engine);
    let old = set
        .as_ref()
        .and_then(|set| find(set, std::slice::from_ref(item)));
    let old = old.and_then(|found| found.first().copied());
    let Some((_, error)) = report.failed.first() else {
        let new: Vec<_> = report.moved.iter().map(|(_, new)| new.clone()).collect();
        if window.mode != Mode::Browser && !new.is_empty() {
            let text = t!("rename-done", name = name);
            if report.can_undo {
                offer_undo(window, text);
            } else {
                say(window, text);
            }
        }
        want(window, engine, new, false, old.or(window.focus));
        return;
    };
    let reason = match error.kind {
        VfsErrorKind::AlreadyExists => t!("rename-exists", name = name),
        VfsErrorKind::NameNotAllowed => t!("rename-wrong"),
        _ => {
            fail(window, t!("rename-failed"), report);
            return;
        }
    };
    if window.mode != Mode::Browser {
        let question = Question::Rename {
            item: item.clone(),
            text: name.to_owned(),
            error: Some(reason),
        };
        confirm::ask(window, question);
    } else if let Some(old) = old
        && window.browser.grid.rename.is_none()
    {
        let field = Rename::new(old, name, false).refused(reason);
        window.browser.grid.rename = Some(field);
    } else {
        say(window, reason);
    }
}

fn undone(window: &mut WindowState, engine: &Engine, report: &FileReport) {
    let back = report.created.len();
    if !report.failed.is_empty() {
        let count = report.failed.len();
        fail(window, t!("trash-undo-failed", count = count), report);
    } else if back > 0 {
        say(window, t!("trash-undone", count = back));
    } else if report.moved.is_empty() && report.gone.is_empty() {
        say(window, t!("trash-nothing"));
    } else {
        say(window, t!("trash-undo-done"));
    }
    let moved = report.moved.iter().map(|(_, now)| now);
    let files: Vec<_> = report.created.iter().chain(moved).cloned().collect();
    want(window, engine, files, false, None);
}

/// Says it with a button that takes it back.
fn offer_undo(window: &mut WindowState, text: String) {
    let notice = Notice::new(text).action(t!("trash-undo")).topic(TOPIC);
    window.offers.say(notice, Command::new("files.undo"));
}

pub(super) fn say(window: &mut WindowState, text: String) {
    window.viewer.say(Notice::new(text).topic(TOPIC));
}

pub(super) fn fail(window: &mut WindowState, text: String, report: &FileReport) {
    let error = report.failed.first();
    say(
        window,
        match error {
            Some((_, error)) => with_reason(text, error),
            None => text,
        },
    );
}

fn with_reason(text: String, error: &VfsError) -> String {
    let reason = match &error.kind {
        VfsErrorKind::ReadOnly if error.place != PlaceId::LOCAL => t!("files-read-only"),
        // What the server itself has said comes first.
        _ if Cause::of(error).is_some() => return format!("{text}. {}", places::explain(error)),
        VfsErrorKind::Busy => t!("files-in-use"),
        VfsErrorKind::PermissionDenied | VfsErrorKind::ReadOnly => t!("files-denied"),
        VfsErrorKind::Unsupported => t!("files-not-here"),
        VfsErrorKind::AlreadyExists => t!("files-taken"),
        VfsErrorKind::NotFound => t!("files-gone"),
        VfsErrorKind::NoSpace => t!("files-no-space"),
        _ if error.place != PlaceId::LOCAL => {
            return format!("{text}. {}", places::explain(error));
        }
        _ => return text,
    };
    format!("{text}. {reason}.")
}

fn want(
    window: &mut WindowState,
    engine: &Engine,
    files: Vec<Location>,
    rename: bool,
    instead_of: Option<ItemId>,
) {
    if files.is_empty() {
        return;
    }
    window.files.parts.done.wanted = Some(Wanted {
        files,
        rename,
        instead_of,
        until: Instant::now() + LISTING,
    });
    look(window, engine);
}

/// Every event of the engine comes by, and one of them is the new listing.
pub(super) fn listed(window: &mut WindowState, engine: &Engine, event: &Event) {
    if matches!(event, Event::SetChanged { set, .. } if window.set == Some(*set)) {
        look(window, engine);
    }
}

fn look(window: &mut WindowState, engine: &Engine) {
    let Some(wanted) = &window.files.parts.done.wanted else {
        return;
    };
    let has_moved = wanted.instead_of.is_some() && wanted.instead_of != window.focus;
    if has_moved || wanted.until < Instant::now() {
        window.files.parts.done.wanted = None;
        return;
    }
    let Some(set) = shown(window, engine) else {
        return;
    };
    let Some(found) = find(&set, &wanted.files) else {
        return;
    };
    let rename = wanted.rename;
    window.files.parts.done.wanted = None;
    let Some(first) = found.first().copied() else {
        return;
    };
    window.focus = Some(first);
    window.dirty |= Dirty::all();
    if window.mode != Mode::Browser {
        return;
    }
    window.browser.moved();
    let grid = &mut window.browser.grid;
    grid.selection.only(first);
    for item in &found {
        grid.selection.add(*item);
    }
    if let Some(index) = set.index_of(first) {
        grid.reveal(index);
    }
    if rename && let Some(row) = set.row(first) {
        let is_folder = row.kind == MediaKind::Folder;
        grid.rename = Some(Rename::new(first, row.name, is_folder));
    }
}

/// The items of these files in the order of the set. `None` when it has none of them.
fn find(set: &SetSnapshot, files: &[Location]) -> Option<Vec<ItemId>> {
    let names: HashSet<String> = files.iter().map(name_of).collect();
    let files: HashSet<&Location> = files.iter().collect();
    let is_one = |item: &ItemId| {
        let row = set.row(*item);
        row.is_some_and(|row| names.contains(row.name))
            && set
                .store
                .location(item.slot)
                .is_some_and(|at| files.contains(&at))
    };
    let items = (0..set.len()).filter_map(|index| set.item_at(index));
    let found: Vec<_> = items.filter(is_one).collect();
    (!found.is_empty()).then_some(found)
}
