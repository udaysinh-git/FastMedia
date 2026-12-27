//! Commands of the whole program: settings, palette, undo, quit.

use super::{CommandDef, CommandState, Contexts, MenuPath, Outcome, Repeat, Request, menus};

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
