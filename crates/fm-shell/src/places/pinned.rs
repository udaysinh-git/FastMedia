//! Folders that the user keeps at the top of the sidebar.

use std::path::{Path, PathBuf};

use fm_config::Pins;
use fm_core::{GridSource as _, MediaKind};
use fm_engine::Engine;
use fm_ui::t;

use super::{shared, tree, url_of, wake};
use crate::args::remote_url;
use crate::browser;
use crate::commands::{
    Command, CommandCx, CommandDef, CommandState, Contexts, Outcome, Repeat, StateCx,
};
use crate::keep;
use crate::redraw::Dirty;
use crate::startup::spawn;
use crate::state::WindowState;

const fn command(name: &'static str, run: fn(&mut CommandCx<'_>) -> Outcome) -> CommandDef {
    CommandDef {
        name,
        contexts: Contexts::BROWSER,
        repeat: Repeat::Ignored,
        menu: None,
        palette: true,
        run,
        state: |_| CommandState::Enabled,
    }
}

/// With a path or an address, or else for the chosen folder or the one in the browser.
pub(crate) const COMMANDS: &[CommandDef] = &[
    command("places.pin", |cx| change(cx, true)),
    command("places.unpin", |cx| change(cx, false)),
];

/// In the order of the user.
pub(crate) fn all() -> Vec<PathBuf> {
    let list = keep::read(|state| state.pins.0.clone());
    list.unwrap_or_default()
        .into_iter()
        .map(Into::into)
        .collect()
}

fn position(pins: &[PathBuf], folder: &Path) -> Option<usize> {
    let folder = tree::key(folder);
    pins.iter().position(|pin| tree::key(pin) == folder)
}

fn set(pins: &[PathBuf]) {
    let pins = pins.iter().map(|pin| pin.to_string_lossy().into_owned());
    let pins = Pins(Some(pins.collect()));
    keep::change(|state| state.pins = pins);
    // The new one may be on a disk that is not there.
    let looks = spawn("pins", || {
        look();
        wake();
    });
    if let Err(error) = looks {
        tracing::warn!(%error, "cannot look at the pinned folders");
    }
}

fn change(cx: &mut CommandCx<'_>, pin: bool) -> Outcome {
    let folder = cx.arg.map(PathBuf::from);
    let Some(folder) = folder.or_else(|| here(cx.engine, cx.window)) else {
        return Outcome::Ignored;
    };
    let mut pins = all();
    match (position(&pins, &folder), pin) {
        (None, true) => pins.push(folder),
        (Some(at), false) => {
            pins.remove(at);
        }
        _ => return Outcome::Done,
    }
    set(&pins);
    cx.window.dirty |= Dirty::BROWSER | Dirty::CHROME;
    Outcome::Done
}

/// The chosen folder, or the one on screen when nothing is chosen.
fn here(engine: &Engine, window: &WindowState) -> Option<PathBuf> {
    if window.browser.grid.selection.is_empty() {
        return window.browser.folder().map(Path::to_owned);
    }
    let set = browser::current(window, engine)?;
    let item = window.focus?;
    if set.row(item)?.kind != MediaKind::Folder {
        return None;
    }
    let at = set.store.location(item.slot)?;
    match at.path.as_local() {
        Some(folder) => Some(folder.to_owned()),
        None => url_of(engine, &at),
    }
}

/// What a menu offers for this folder, or for the one that the command would take.
pub(crate) fn entry(cx: &StateCx<'_>) -> (Command, String) {
    let folder = here(cx.engine, cx.window);
    offer(folder.as_deref(), None)
}

/// `arg` goes with the command.
pub(crate) fn offer(folder: Option<&Path>, arg: Option<&str>) -> (Command, String) {
    let is_pinned = folder.is_some_and(|folder| position(&all(), folder).is_some());
    let (name, title) = if is_pinned {
        ("places.unpin", t!("sidebar-unpin"))
    } else {
        ("places.pin", t!("sidebar-pin"))
    };
    let command = Command {
        arg: arg.map(Into::into),
        ..Command::new(name)
    };
    (command, title)
}

/// Puts a pin before the one that is at `to` now, or behind the last one.
pub(crate) fn put(from: usize, to: usize) {
    let mut pins = all();
    if reorder(&mut pins, from, to) {
        set(&pins);
    }
}

fn reorder(pins: &mut Vec<PathBuf>, from: usize, to: usize) -> bool {
    if from >= pins.len() || to > pins.len() || to == from || to == from + 1 {
        return false;
    }
    let pin = pins.remove(from);
    pins.insert(if to > from { to - 1 } else { to }, pin);
    true
}

/// Finds the pins that are not there. Not on the interface thread.
pub(super) fn look() {
    let mut missing = all();
    missing.retain(|pin| remote_url(pin).is_none() && !pin.is_dir());
    shared().missing = missing.into();
}

pub(crate) fn is_missing(pin: &Path) -> bool {
    shared().missing.iter().any(|missing| missing == pin)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::tests::Bench;
    use crate::state::Mode;

    #[test]
    fn folders_are_pinned_once_and_moved() {
        let mut bench = Bench::new(Mode::Browser);
        let run = |bench: &mut Bench, name, folder: &str| {
            let command = Command {
                arg: Some(folder.into()),
                ..Command::new(name)
            };
            assert_eq!(bench.run(&command), Outcome::Done);
        };
        for folder in ["/a", "/b", "sftp://nas/c", "/b/"] {
            run(&mut bench, "places.pin", folder);
        }
        put(2, 0);
        assert_eq!(all(), ["sftp://nas/c", "/a", "/b"].map(PathBuf::from));
        put(0, 3);
        put(1, 2);
        run(&mut bench, "places.unpin", "/a/");
        assert_eq!(all(), ["/b", "sftp://nas/c"].map(PathBuf::from));
        // Without an argument it needs a folder on screen.
        assert_eq!(bench.run(&Command::new("places.pin")), Outcome::Ignored);
    }
}
