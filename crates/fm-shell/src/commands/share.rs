//! Links to files on a server.

use fm_core::{GridSource as _, Location, MediaKind};
use fm_ui::{TextId, text_id};

use super::files::command;
use super::{CommandCx, CommandDef, CommandState, Contexts, Outcome, Request, StateCx};
use crate::files::{done, share};
use crate::state::Mode;

const CANNOT: TextId = text_id!("share-cannot");
const READ_ONLY: TextId = text_id!("files-read-only");

pub const COMMANDS: &[CommandDef] = &[command(
    "files.share",
    Contexts::BROWSER.union(Contexts::VIEWER),
    run,
    state,
)];

fn state(cx: &StateCx<'_>) -> CommandState {
    let item = if cx.window.mode == Mode::Browser {
        done::folder(cx.window, cx.engine)
    } else {
        done::shown(cx.window, cx.engine).and_then(|set| set.store.location(cx.window.focus?.slot))
    };
    let servers = cx.engine.servers();
    match item {
        Some(at) if servers.is_read_only(&at) => CommandState::Disabled(READ_ONLY),
        Some(at) if servers.can_share(&at) => CommandState::Enabled,
        _ => CommandState::Disabled(CANNOT),
    }
}

/// The selection, or the open folder when nothing is selected.
fn run(cx: &mut CommandCx<'_>) -> Outcome {
    if cx.arg == Some(share::COPY) {
        let Some(link) = share::link(cx.window) else {
            return Outcome::Ignored;
        };
        cx.requests.push(Request::CopyText(link));
        cx.window.viewer.say(share::copied());
        return Outcome::Done;
    }
    let Some(set) = done::shown(cx.window, cx.engine) else {
        return Outcome::Ignored;
    };
    let items: Vec<_> = if cx.window.mode == Mode::Browser {
        cx.window.browser.grid.selection.items().collect()
    } else {
        cx.window.focus.into_iter().collect()
    };
    let items = items.into_iter();
    let mut items: Vec<(Location, bool)> = items
        .filter_map(|item| {
            let is_folder = set.row(item)?.kind == MediaKind::Folder;
            Some((set.store.location(item.slot)?, is_folder))
        })
        .collect();
    if items.is_empty()
        && let Some(folder) = done::folder(cx.window, cx.engine)
    {
        items.push((folder, true));
    }
    if items.is_empty() {
        return Outcome::Ignored;
    }
    share::ask(cx.window, cx.engine.servers(), items);
    Outcome::Done
}
