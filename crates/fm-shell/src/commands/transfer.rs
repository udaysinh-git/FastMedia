//! Files that go to another folder, by the clipboard or directly.

use std::path::{Path, PathBuf};

use fm_config::UserFolder;
use fm_core::{GridSource as _, Location, MediaKind, PlaceId, VPath};
use fm_engine::{Command as ToEngine, Engine, FileOp, Transfer};
use fm_platform::clipboard::{self, Files};
use fm_ui::widgets::Notice;
use fm_ui::{TextId, t, text_id};

use super::files::{changeable, chosen, command, enabled, has_folder, is_remote};
use super::media::clip;
use super::{Command, CommandCx, CommandDef, CommandState, Contexts, Outcome, StateCx};
use crate::args::remote_url;
use crate::files::{self, done, targets, unfinished};
use crate::places;
use crate::redraw::Dirty;
use crate::startup::spawn;
use crate::state::{Mode, WindowState};

/// Also for the file in the viewer.
const BOTH: Contexts = Contexts::BROWSER.union(Contexts::VIEWER);
const NOTHING: TextId = text_id!("transfer-nothing");
const NOTHING_RUNS: TextId = text_id!("transfer-none");
const SAME_FOLDER: TextId = text_id!("transfer-same-folder");
const NO_DOWNLOADS: TextId = text_id!("transfer-no-downloads");
const OPEN_FIRST: TextId = text_id!("transfer-open-first");
const NONE_LEFT: TextId = text_id!("transfer-none-left");
const ONLY_SERVERS: TextId = text_id!("offline-only-servers");
const NOT_KEPT: TextId = text_id!("offline-not-kept");
const NO_FOLDER: TextId = text_id!("size-no-folder");
/// For files that were dropped on a folder of a server.
pub(crate) const DROPPED: &str = "dropped";

pub const COMMANDS: &[CommandDef] = &[
    command("files.copy", BOTH, copy, enabled),
    command("files.cut", Contexts::BROWSER, |cx| put(cx, true), enabled),
    command("files.paste", Contexts::BROWSER, paste, has_folder),
    // Without an argument they ask for the folder. The argument is a path, or the digit of a folder
    // in that dialog.
    command(
        "files.copy_to",
        BOTH,
        |cx| to_folder(cx, Transfer::Copy),
        enabled,
    ),
    command(
        "files.move_to",
        BOTH,
        |cx| to_folder(cx, Transfer::Move),
        enabled,
    ),
    // Into the folder for downloads.
    command("files.save_copy", BOTH, save_copy, enabled),
    // The chosen folder, or the open one.
    command(
        "files.folder_size",
        Contexts::BROWSER,
        |cx| match any_folder(cx.window, cx.engine) {
            Some(folder) => {
                files::size::count(cx.window, cx.engine, &folder);
                Outcome::Done
            }
            None => Outcome::Ignored,
        },
        |cx| match any_folder(cx.window, cx.engine) {
            Some(_) => CommandState::Enabled,
            None => CommandState::Disabled(NO_FOLDER),
        },
    ),
    // Of a server: the chosen folder, or the open one.
    command(
        "files.keep_offline",
        Contexts::BROWSER,
        |cx| match server_folder(cx.window, cx.engine) {
            Some(folder) => {
                files::send(cx.window, cx.engine, FileOp::KeepOffline { folder });
                Outcome::Done
            }
            None => Outcome::Refused(ONLY_SERVERS),
        },
        |cx| match server_folder(cx.window, cx.engine) {
            Some(folder) if cx.engine.servers().may_keep(&folder) => CommandState::Enabled,
            _ => CommandState::Disabled(ONLY_SERVERS),
        },
    ),
    command(
        "files.drop_offline",
        Contexts::BROWSER,
        drop_offline,
        |cx| match server_folder(cx.window, cx.engine) {
            Some(folder) if cx.engine.servers().is_offline_folder(&folder) => CommandState::Enabled,
            _ => CommandState::Disabled(NOT_KEPT),
        },
    ),
    command("files.cancel", BOTH, cancel, is_running),
    command("files.pause", BOTH, pause, can_pause),
    command("files.resume", BOTH, resume, has_unfinished),
    command("files.discard", BOTH, discard, has_unfinished),
];

fn at(path: impl Into<PathBuf>) -> Location {
    Location {
        place: PlaceId::LOCAL,
        path: VPath::local(path.into()),
        member: None,
    }
}

/// The folder of a server that a command is about.
fn server_folder(window: &WindowState, engine: &Engine) -> Option<Location> {
    any_folder(window, engine).filter(|folder| folder.place != PlaceId::LOCAL)
}

/// The folder that a command is about.
fn any_folder(window: &WindowState, engine: &Engine) -> Option<Location> {
    let set = done::shown(window, engine)?;
    let mut chosen = window.browser.grid.selection.items();
    let folder = match (chosen.next(), chosen.next()) {
        (None, _) => done::folder(window, engine)?,
        (Some(item), None) if set.row(item)?.kind == MediaKind::Folder => {
            set.store.location(item.slot)?
        }
        _ => return None,
    };
    folder.member.is_none().then_some(folder)
}

fn drop_offline(cx: &mut CommandCx<'_>) -> Outcome {
    let Some(folder) = server_folder(cx.window, cx.engine) else {
        return Outcome::Refused(NOT_KEPT);
    };
    let servers = cx.engine.servers();
    let text = t!("offline-dropped", name = done::name_of(&folder));
    let dropped = spawn("servers", move || {
        if let Err(error) = servers.drop_offline(&folder) {
            tracing::warn!(error, "cannot remove a kept folder");
        }
        places::wake();
    });
    if let Err(error) = dropped {
        tracing::error!(%error, "cannot remove a kept folder");
        return Outcome::Ignored;
    }
    cx.window.viewer.say(Notice::new(text));
    cx.window.dirty |= Dirty::BROWSER;
    Outcome::Done
}

fn put(cx: &mut CommandCx<'_>, cut: bool) -> Outcome {
    let items = match if cut { changeable(cx) } else { chosen(cx) } {
        Ok(items) => items,
        Err(outcome) => return outcome,
    };
    let is_packed = |item: &Location| fm_engine::is_in_local_archive(&item.path, false);
    if items.iter().any(|item| is_remote(item) || is_packed(item)) {
        // Other programs get copies of them, which take their time.
        if let Err(error) = clipboard::clear() {
            tracing::debug!(%error, "cannot empty the clipboard");
        }
        files::set_cut(if cut { items.clone() } else { Vec::new() });
        files::set_from_server(items.clone(), cut);
        if !cut {
            files::handed::for_clipboard(cx.window, cx.engine, items);
        }
        cx.window.dirty |= Dirty::BROWSER | Dirty::CHROME;
        return Outcome::Done;
    }
    files::set_from_server(Vec::new(), false);
    let paths = items.iter().filter_map(|item| item.path.as_local());
    let paths = paths.map(Path::to_owned).collect();
    if let Err(error) = clipboard::put(&Files { paths, cut }) {
        tracing::warn!(%error, "cannot put the files on the clipboard");
        let text = t!("transfer-failed", count = items.len());
        cx.window.viewer.say(Notice::new(text));
        files::set_cut(Vec::new());
    } else {
        files::set_cut(if cut { items } else { Vec::new() });
    }
    cx.window.dirty |= Dirty::BROWSER | Dirty::CHROME;
    Outcome::Done
}

fn copy(cx: &mut CommandCx<'_>) -> Outcome {
    let done = put(cx, false);
    if done == Outcome::Done && cx.window.mode != Mode::Browser {
        clip::join_files(cx);
    }
    done
}

fn paste(cx: &mut CommandCx<'_>) -> Outcome {
    let Some(to) = done::folder(cx.window, cx.engine) else {
        return Outcome::Ignored;
    };
    if cx.arg == Some(DROPPED) {
        let items: Vec<_> = cx
            .window
            .places
            .take_dropped()
            .into_iter()
            .map(|path| at(std::path::absolute(&path).unwrap_or(path)))
            .collect();
        if items.is_empty() {
            return Outcome::Ignored;
        }
        let how = Transfer::Copy;
        files::send(cx.window, cx.engine, FileOp::Transfer { items, to, how });
        return Outcome::Done;
    }
    let files = clipboard::take().unwrap_or_else(|error| {
        tracing::warn!(%error, "cannot read the clipboard");
        None
    });
    let (items, cut) = match files {
        Some(Files { paths, .. }) if files::handed::is_ours(&paths) => files::from_server(),
        Some(Files { paths, cut }) => {
            files::set_from_server(Vec::new(), false);
            (paths.into_iter().map(at).collect(), cut)
        }
        None => files::from_server(),
    };
    if items.is_empty() {
        files::set_cut(Vec::new());
        cx.window.dirty |= Dirty::BROWSER;
        return Outcome::Refused(NOTHING);
    }
    if cut && items.iter().all(|item| done::is_right_in(item, &to)) {
        return Outcome::Refused(SAME_FOLDER);
    }
    // Also those that another program has cut: they can be pasted once.
    files::set_cut(if cut { items.clone() } else { Vec::new() });
    let how = if cut { Transfer::Move } else { Transfer::Copy };
    files::send(cx.window, cx.engine, FileOp::Transfer { items, to, how });
    Outcome::Done
}

fn save_copy(cx: &mut CommandCx<'_>) -> Outcome {
    let items = match chosen(cx) {
        Ok(items) => items,
        Err(outcome) => return outcome,
    };
    let folder = cx.window.settings.transfers.folder.clone().or_else(|| {
        let folders = fm_config::user_folders().into_iter();
        let mut downloads = folders.filter(|(kind, _)| *kind == UserFolder::Downloads);
        downloads.next().map(|(_, path)| path)
    });
    let Some(folder) = folder else {
        return Outcome::Refused(NO_DOWNLOADS);
    };
    let (to, how) = (at(folder), Transfer::Copy);
    files::send(cx.window, cx.engine, FileOp::Transfer { items, to, how });
    Outcome::Done
}

fn to_folder(cx: &mut CommandCx<'_>, how: Transfer) -> Outcome {
    let asked_for = targets::asked_for(cx.window);
    let from_grid = || match how {
        Transfer::Copy => chosen(cx),
        Transfer::Move => changeable(cx),
    };
    let items = match asked_for.map_or_else(from_grid, Ok) {
        Ok(items) => items,
        Err(outcome) => return outcome,
    };
    let folder = match cx.arg {
        None => None,
        Some(arg) if remote_url(Path::new(arg)).is_some() => Some(PathBuf::from(arg)),
        Some(arg) => match arg.parse() {
            Ok(digit) => targets::behind(cx.window, digit),
            Err(_) => std::path::absolute(arg).ok(),
        },
    };
    let Some(folder) = folder else {
        targets::ask(cx.window, how, items);
        return Outcome::Done;
    };
    let to = match remote_url(&folder) {
        // Only a server that was opened before, since this may not wait for the network.
        Some(url) => match cx.engine.servers().at(url) {
            Some(to) => to,
            None => return Outcome::Refused(OPEN_FIRST),
        },
        None => at(folder.clone()),
    };
    targets::remember(&folder);
    let op = FileOp::Transfer { items, to, how };
    if !done::remove(cx.window, cx.engine, op) {
        // It was the last one.
        cx.commands.push(Command::new("view.browser"));
    }
    Outcome::Done
}

fn is_running(cx: &StateCx<'_>) -> CommandState {
    match cx.window.files.running() {
        Some(_) => CommandState::Enabled,
        None => CommandState::Disabled(NOTHING_RUNS),
    }
}

fn cancel(cx: &mut CommandCx<'_>) -> Outcome {
    let Some(op) = cx.window.files.running() else {
        return Outcome::Ignored;
    };
    cx.engine.send(ToEngine::CancelOp(op));
    Outcome::Done
}

fn can_pause(cx: &StateCx<'_>) -> CommandState {
    match cx.window.files.pausable() {
        Some(_) => CommandState::Enabled,
        None => CommandState::Disabled(NOTHING_RUNS),
    }
}

fn pause(cx: &mut CommandCx<'_>) -> Outcome {
    let Some(op) = cx.window.files.pausable() else {
        return Outcome::Ignored;
    };
    cx.engine.send(ToEngine::PauseOp(op));
    Outcome::Done
}

fn has_unfinished(_: &StateCx<'_>) -> CommandState {
    match unfinished::count() {
        0 => CommandState::Disabled(NONE_LEFT),
        _ => CommandState::Enabled,
    }
}

fn resume(cx: &mut CommandCx<'_>) -> Outcome {
    for op in unfinished::take() {
        files::send(cx.window, cx.engine, op);
    }
    cx.window.dirty |= Dirty::BROWSER | Dirty::CHROME;
    Outcome::Done
}

fn discard(cx: &mut CommandCx<'_>) -> Outcome {
    unfinished::forget(cx.engine);
    cx.window.dirty |= Dirty::BROWSER | Dirty::CHROME;
    Outcome::Done
}
