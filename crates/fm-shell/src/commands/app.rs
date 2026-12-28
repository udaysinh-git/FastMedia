//! Commands of the whole program: settings, palette, undo, quit.

use super::{
    CommandCx, CommandDef, CommandState, Contexts, MenuPath, Outcome, Repeat, Request, browse,
    menus,
};
use crate::args::remote_url;
use crate::browser::Way;
use crate::palette;
use crate::places::{PICKED, Picked};
use crate::settings;
use crate::state::Mode;

pub const COMMANDS: &[CommandDef] = &[
    CommandDef {
        name: "app.new_window",
        contexts: Contexts::EVERYWHERE,
        repeat: Repeat::Ignored,
        menu: Some(MenuPath {
            path: &[menus::FILE],
            group: 0,
        }),
        palette: true,
        run: |cx| {
            cx.requests.push(Request::NewWindow);
            Outcome::Done
        },
        state: |_| CommandState::Enabled,
    },
    // Shows the dialog of the system, or opens the path in its argument.
    CommandDef {
        name: "app.open",
        contexts: Contexts::EVERYWHERE,
        repeat: Repeat::Ignored,
        menu: Some(MenuPath {
            path: &[menus::FILE],
            group: 0,
        }),
        palette: true,
        run: open,
        state: |_| CommandState::Enabled,
    },
    CommandDef {
        name: "app.open_folder",
        contexts: Contexts::EVERYWHERE,
        repeat: Repeat::Ignored,
        menu: Some(MenuPath {
            path: &[menus::FILE],
            group: 0,
        }),
        palette: true,
        run: |cx| ask(cx, true),
        state: |_| CommandState::Enabled,
    },
    // Opens and closes the page. The argument is a section or the key of a setting.
    CommandDef {
        name: "app.settings",
        contexts: Contexts::EVERYWHERE,
        repeat: Repeat::Ignored,
        menu: Some(MenuPath {
            path: &[menus::FILE],
            group: 8,
        }),
        palette: true,
        run: settings::command,
        state: |_| CommandState::Enabled,
    },
    // Opens and closes the list of all commands. The argument is a text for its field.
    CommandDef {
        name: "app.palette",
        contexts: Contexts::EVERYWHERE,
        repeat: Repeat::Ignored,
        menu: Some(MenuPath {
            path: &[menus::VIEW],
            group: 8,
        }),
        palette: true,
        run: palette::command,
        state: |_| CommandState::Enabled,
    },
    // The list of keys on the settings page. The argument is a command to look at.
    CommandDef {
        name: "app.keys",
        contexts: Contexts::EVERYWHERE,
        repeat: Repeat::Ignored,
        menu: None,
        palette: true,
        run: settings::show_keys,
        state: |_| CommandState::Enabled,
    },
    CommandDef {
        name: "app.quit",
        contexts: Contexts::EVERYWHERE,
        repeat: Repeat::Ignored,
        menu: Some(MenuPath {
            path: &[menus::FILE],
            group: 9,
        }),
        palette: true,
        run: |cx| {
            cx.requests.push(Request::Quit);
            Outcome::Done
        },
        state: |_| CommandState::Enabled,
    },
];

fn open(cx: &mut CommandCx<'_>) -> Outcome {
    match cx.arg {
        None => ask(cx, false),
        Some(PICKED) => {
            for picked in cx.window.places.picks.take() {
                match picked {
                    Picked::Folder(folder) => {
                        browse::visit(cx, folder, Way::New, None);
                    }
                    Picked::Files(files) => {
                        if cx.window.mode == Mode::Browser {
                            cx.window.places.opened_here.set(true);
                        }
                        cx.requests.push(Request::OpenHere(files));
                    }
                }
            }
            Outcome::Done
        }
        Some(path) => {
            cx.window.places.picks.look(vec![path.into()]);
            Outcome::Done
        }
    }
}

/// The dialog begins in the folder on screen.
fn ask(cx: &mut CommandCx<'_>, folder: bool) -> Outcome {
    let start = cx.window.browser.folder();
    let start = start.filter(|start| remote_url(start).is_none());
    cx.window.places.picks.ask(folder, start.map(Into::into));
    Outcome::Done
}
