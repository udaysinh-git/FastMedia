//! Folders, places and connections. M2 and M4.

use std::path::{Path, PathBuf};

use fm_config::Connection;
use fm_engine::Command as EngineCommand;

use super::{
    CommandCx, CommandDef, CommandState, Contexts, MenuPath, Outcome, Repeat, Request, StateCx,
    browse, menus,
};
use crate::args::remote_url;
use crate::browser::Way;
use crate::places::{self, disconnect};
use crate::redraw::Dirty;
use crate::state::Mode;

const fn command(
    name: &'static str,
    menu: Option<MenuPath>,
    run: fn(&mut CommandCx<'_>) -> Outcome,
) -> CommandDef {
    CommandDef {
        name,
        contexts: Contexts::BROWSER.union(Contexts::VIEWER),
        repeat: Repeat::Ignored,
        menu,
        palette: true,
        run,
        state: enabled,
    }
}

fn enabled(_: &StateCx<'_>) -> CommandState {
    CommandState::Enabled
}

pub const COMMANDS: &[CommandDef] = &[
    command(
        "places.add",
        Some(MenuPath {
            path: &[menus::FILE],
            group: 1,
        }),
        // With an address, and after a line break the name.
        |cx| {
            let (address, name) = match cx.arg.map(|arg| arg.split_once('\n').unwrap_or((arg, "")))
            {
                Some((address, name)) => (Some(address), Some(name)),
                None => (None, None),
            };
            let servers = cx.engine.servers();
            cx.window.places.add(address, name, &servers);
            shown(cx)
        },
    ),
    // With a path or an address.
    command("places.open", None, open),
    // With the id of a connection, like the next ones.
    command("places.edit", None, |cx| match named(cx) {
        Some(connection) => {
            cx.window.places.edit(connection);
            shown(cx)
        }
        None => Outcome::Ignored,
    }),
    command("places.remove", None, |cx| match named(cx) {
        Some(connection) => {
            cx.window.places.remove(connection, cx.engine.servers());
            shown(cx)
        }
        None => Outcome::Ignored,
    }),
    command("places.move_up", None, |cx| shift(cx, true)),
    command("places.move_down", None, |cx| shift(cx, false)),
    command("places.disconnect", None, |cx| match named(cx) {
        Some(connection) => {
            disconnect(cx.engine, &connection);
            shown(cx)
        }
        None => Outcome::Ignored,
    }),
    command("places.sign_in", None, |cx| match here(cx) {
        Some((folder, connection)) => {
            cx.window.places.sign_in(connection, &folder);
            shown(cx)
        }
        None => Outcome::Ignored,
    }),
    command("places.retry", None, retry),
    // The argument is the text.
    command(
        "places.search",
        Some(MenuPath {
            path: &[menus::GO],
            group: 3,
        }),
        |cx| {
            let text = format!("?{}", cx.arg.unwrap_or_default());
            cx.window.palette.open(&text);
            shown(cx)
        },
    ),
];

fn shown(cx: &mut CommandCx<'_>) -> Outcome {
    cx.window.dirty |= Dirty::CHROME | Dirty::BROWSER;
    Outcome::Done
}

/// The connection that the argument names, or the one of the folder on screen.
fn named(cx: &CommandCx<'_>) -> Option<Connection> {
    match cx.arg {
        Some(id) => places::find(id.trim()),
        None => here(cx).map(|(_, connection)| connection),
    }
}

/// The folder or file on screen when it is on a server.
fn here(cx: &CommandCx<'_>) -> Option<(PathBuf, Connection)> {
    let folder = if cx.window.mode == Mode::Browser {
        cx.window.browser.folder()?.to_owned()
    } else {
        let set = cx.engine.snapshot(cx.window.set?)?;
        let location = set.store.location(cx.window.focus?.slot)?;
        places::url_of(cx.engine, &location)?
    };
    let connection = places::connection_of(&folder)?;
    Some((folder, connection))
}

fn shift(cx: &mut CommandCx<'_>, up: bool) -> Outcome {
    match named(cx) {
        Some(connection) => {
            places::shift(cx.engine, connection, up);
            shown(cx)
        }
        None => Outcome::Ignored,
    }
}

fn open(cx: &mut CommandCx<'_>) -> Outcome {
    let Some(path) = cx.arg.map(Path::new) else {
        return Outcome::Ignored;
    };
    cx.window.browser.sidebar_over = false;
    let path = path.to_owned();
    if remote_url(&path).is_some_and(fm_engine::is_remote_file) {
        cx.requests.push(Request::OpenFolder(path));
        return Outcome::Done;
    }
    browse::visit(cx, path, Way::New, None)
}

/// Connects again and asks for the same folder.
fn retry(cx: &mut CommandCx<'_>) -> Outcome {
    let Some((_, connection)) = here(cx) else {
        return Outcome::Ignored;
    };
    cx.engine.servers().renew(&connection);
    if cx.window.mode == Mode::Browser {
        return browse::travel(cx, Way::Again);
    }
    let Some(set) = cx.window.set else {
        return Outcome::Ignored;
    };
    cx.engine.send(EngineCommand::Refresh { set });
    shown(cx)
}
