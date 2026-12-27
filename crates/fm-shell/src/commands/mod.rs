//! All commands, one file per area. The files here never change their names, so the areas can be
//! filled side by side. M1.9 writes the registry: search by name, titles, menus and the tests that
//! every command has a title, a context and a way to reach it.

pub mod app;
pub mod browse;
mod def;
pub mod edit;
pub mod files;
pub mod image;
pub mod model;
pub mod nav;
pub mod places;
pub mod playback;
pub mod view;
pub mod window;

pub use def::{
    Command, CommandCx, CommandDef, CommandId, CommandState, Contexts, MenuPath, Outcome, Repeat,
    Request, StateCx,
};

/// Every area in the order of the palette.
pub static AREAS: [&[CommandDef]; 11] = [
    app::COMMANDS,
    window::COMMANDS,
    nav::COMMANDS,
    view::COMMANDS,
    image::COMMANDS,
    playback::COMMANDS,
    model::COMMANDS,
    browse::COMMANDS,
    files::COMMANDS,
    places::COMMANDS,
    edit::COMMANDS,
];

/// Finds a command by name and runs it. The only way to run one, for keys, menus, buttons and
/// scripts alike. Checks `CommandDef::state` first.
pub fn run(_command: &Command, _cx: &mut CommandCx<'_>) -> Outcome {
    Outcome::Ignored
}

/// Reads a command as `keys.toml` and scripts write it: the name, then an argument after a space.
/// `None` when no command has this name.
pub fn parse(_text: &str) -> Option<Command> {
    None
}
