//! Files that go to another folder, by the clipboard or directly.

use std::path::{Path, PathBuf};

use fm_core::{Location, PlaceId, VPath};
use fm_engine::{Command as ToEngine, FileOp, Transfer};
use fm_platform::clipboard::{self, Files};
use fm_ui::widgets::Notice;
use fm_ui::{TextId, t, text_id};

use super::files::{NOT_HERE, chosen, command, enabled, has_folder};
use super::media::clip;
use super::{Command, CommandCx, CommandDef, CommandState, Contexts, Outcome, StateCx};
use crate::args::remote_url;
use crate::files::{self, done, targets};
use crate::redraw::Dirty;
use crate::state::Mode;

/// Also for the file in the viewer.
const BOTH: Contexts = Contexts::BROWSER.union(Contexts::VIEWER);
const NOTHING: TextId = text_id!("transfer-nothing");
const NOTHING_RUNS: TextId = text_id!("transfer-none");
const SAME_FOLDER: TextId = text_id!("transfer-same-folder");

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
    command("files.cancel", BOTH, cancel, is_running),
];

fn at(path: impl Into<PathBuf>) -> Location {
    Location {
        place: PlaceId::LOCAL,
        path: VPath::local(path.into()),
        member: None,
    }
}

fn put(cx: &mut CommandCx<'_>, cut: bool) -> Outcome {
    let items = match chosen(cx) {
        Ok(items) => items,
        Err(outcome) => return outcome,
    };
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
    let Some(folder) = cx.window.browser.folder().map(Path::to_owned) else {
        return Outcome::Ignored;
    };
    let files = clipboard::take().unwrap_or_else(|error| {
        tracing::warn!(%error, "cannot read the clipboard");
        None
    });
    let Some(Files { paths, cut }) = files else {
        files::set_cut(Vec::new());
        cx.window.dirty |= Dirty::BROWSER;
        return Outcome::Refused(NOTHING);
    };
    let is_here = |path: &PathBuf| path.parent() == Some(&*folder);
    if cut && paths.iter().all(is_here) {
        return Outcome::Refused(SAME_FOLDER);
    }
    let items: Vec<_> = paths.into_iter().map(at).collect();
    // Also those that another program has cut: they can be pasted once.
    files::set_cut(if cut { items.clone() } else { Vec::new() });
    let how = if cut { Transfer::Move } else { Transfer::Copy };
    let to = at(folder);
    files::send(cx.window, cx.engine, FileOp::Transfer { items, to, how });
    Outcome::Done
}

fn to_folder(cx: &mut CommandCx<'_>, how: Transfer) -> Outcome {
    let asked_for = targets::asked_for(cx.window);
    let items = match asked_for.map_or_else(|| chosen(cx), Ok) {
        Ok(items) => items,
        Err(outcome) => return outcome,
    };
    let folder = match cx.arg {
        None => None,
        Some(arg) if remote_url(Path::new(arg)).is_some() => {
            return Outcome::Refused(NOT_HERE);
        }
        Some(arg) => match arg.parse() {
            Ok(digit) => targets::behind(cx.window, digit),
            Err(_) => std::path::absolute(arg).ok(),
        },
    };
    let Some(folder) = folder else {
        targets::ask(cx.window, how, items);
        return Outcome::Done;
    };
    targets::remember(&folder);
    let to = at(folder);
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
