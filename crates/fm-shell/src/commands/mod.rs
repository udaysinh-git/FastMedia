//! All commands, one file per area. The files here never change their names, so the areas can be
//! filled side by side. An entry in the slice of an area is all that a command needs, with its title
//! `cmd-<area>-<verb>` in the text file of the area. An area can have several slices. The default keys are in
//! `input/default_keys.toml`, which already names the commands of the UI spec.

pub mod app;
pub mod browse;
pub(crate) mod choices;
mod def;
pub mod edit;
pub mod external;
pub mod files;
pub mod go;
pub mod image;
pub mod marks;
pub(crate) mod media;
pub mod model;
pub mod nav;
pub mod panes;
pub mod places;
pub mod playback;
pub mod select;
pub mod share;
pub mod transfer;
pub mod view;
pub mod window;

use crate::browser::{additions, filter, go_to, menu};
use crate::places::pinned;

pub use def::{
    Command, CommandCx, CommandDef, CommandId, CommandState, Contexts, MenuPath, Outcome, Repeat,
    Request, StateCx,
};

pub use def::{NOT_YET, not_yet};

/// Every area in the order of the palette.
pub static AREAS: [&[CommandDef]; 23] = [
    app::COMMANDS,
    window::COMMANDS,
    menu::COMMANDS,
    nav::COMMANDS,
    view::COMMANDS,
    image::COMMANDS,
    playback::COMMANDS,
    model::COMMANDS,
    browse::COMMANDS,
    go::COMMANDS,
    select::COMMANDS,
    filter::COMMANDS,
    additions::COMMANDS,
    panes::COMMANDS,
    files::COMMANDS,
    share::COMMANDS,
    transfer::COMMANDS,
    external::COMMANDS,
    marks::COMMANDS,
    places::COMMANDS,
    go_to::COMMANDS,
    pinned::COMMANDS,
    edit::COMMANDS,
];

/// For each slice of [`AREAS`] the part of its names before the first dot, which is also the name of
/// the text file.
pub const AREA_NAMES: [&str; 23] = [
    "app", "window", "window", "nav", "view", "image", "playback", "model", "browse", "browse",
    "browse", "browse", "browse", "browse", "files", "files", "files", "files", "files", "places",
    "places", "places", "edit",
];

/// Titles for [`MenuPath`], in the order of the menu bar.
pub mod menus {
    use fm_ui::TextId;

    pub const FILE: TextId = TextId("menu-file");
    pub const VIEW: TextId = TextId("menu-view");
    pub const GO: TextId = TextId("menu-go");
    pub const IMAGE: TextId = TextId("menu-image");
    pub const WINDOW: TextId = TextId("menu-window");
    pub const ALL: [TextId; 5] = [FILE, VIEW, GO, IMAGE, WINDOW];
}

/// Finds a command by name and runs it. The only way to run one, for keys, menus, buttons and
/// scripts alike. Checks `CommandDef::state` first.
///
/// Also takes the steps that [`crate::input::Router`] makes of a key, see `crate::input::step`.
pub fn run(command: &Command, cx: &mut CommandCx<'_>) -> Outcome {
    if let Some(outcome) = crate::input::step::run(command, cx) {
        return outcome;
    }
    let Some(def) = find(command.id.0) else {
        tracing::warn!(command = ?command.id, "there is no such command");
        return Outcome::Ignored;
    };
    let state = (def.state)(&StateCx {
        engine: cx.engine,
        window: cx.window,
    });
    match state {
        CommandState::Disabled(reason) => Outcome::Refused(reason),
        CommandState::Enabled | CommandState::Checked(_) => (def.run)(cx),
    }
}

/// Reads a command as `keys.toml` and scripts write it: the name, then an argument after a space.
/// `None` when no command has this name.
pub fn parse(text: &str) -> Option<Command> {
    let text = text.trim();
    let (name, arg) = match text.split_once(char::is_whitespace) {
        Some((name, arg)) => (name, Some(arg.trim_start().into())),
        None => (text, None),
    };
    let def = find(name)?;
    Some(Command {
        id: CommandId(def.name),
        arg,
    })
}

/// The form that [`parse`] reads.
impl std::fmt::Display for Command {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.id.0)?;
        match &self.arg {
            Some(arg) => write!(f, " {arg}"),
            None => Ok(()),
        }
    }
}

pub fn find(name: &str) -> Option<&'static CommandDef> {
    all().find(|def| def.name == name)
}

/// Every command, area by area.
pub fn all() -> impl Iterator<Item = &'static CommandDef> {
    AREAS.iter().chain(media::COMMANDS).copied().flatten()
}

/// The name of a command as part of a text id: `view.zoom_in` has the title `cmd-view-zoom-in`.
pub fn title_id(name: &str) -> String {
    format!("cmd-{}", name.replace(['.', '_'], "-"))
}

#[cfg(test)]
pub mod tests {
    use std::collections::HashSet;
    use std::path::Path;
    use std::sync::Arc;
    use std::time::Instant;

    use fm_core::{Size, ViewId};
    use fm_engine::{Engine, EngineConfig};
    use fm_gpu::Rect;

    use super::*;
    use crate::state::{Mode, WindowState};

    /// Runs commands on a window without a window.
    pub struct Bench {
        pub engine: Engine,
        pub window: WindowState,
        pub commands: Vec<Command>,
        pub requests: Vec<Request>,
    }

    impl Bench {
        pub fn new(mode: Mode) -> Self {
            let config = EngineConfig {
                canvas: Size::new(100, 100),
                cache_bytes: Some(1 << 20),
            };
            Self {
                engine: Engine::start(config, Arc::new(|| ())),
                window: WindowState::new(ViewId(0), mode),
                commands: Vec::new(),
                requests: Vec::new(),
            }
        }

        pub fn run(&mut self, command: &Command) -> Outcome {
            run(
                command,
                &mut CommandCx {
                    engine: &self.engine,
                    window: &mut self.window,
                    arg: command.arg.as_deref(),
                    viewport: Rect::new(0.0, 0.0, 100.0, 100.0),
                    scale: 1.0,
                    now: Instant::now(),
                    commands: &mut self.commands,
                    requests: &mut self.requests,
                },
            )
        }
    }

    /// The ids in the text file of an area.
    fn texts(area: &str) -> HashSet<String> {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../locales/en");
        let text = std::fs::read_to_string(folder.join(format!("{area}.ftl"))).unwrap();
        let ids = text.lines().filter_map(|line| line.split_once(" = "));
        ids.filter(|(id, text)| !id.starts_with([' ', '#']) && !text.trim().is_empty())
            .map(|(id, _)| id.to_owned())
            .collect()
    }

    #[test]
    fn every_command_has_a_title_a_context_and_a_way_to_reach_it() {
        let mut names = HashSet::new();
        let planned = texts("planned");
        for (area, commands) in AREA_NAMES.into_iter().zip(AREAS) {
            let texts = texts(area);
            for def in commands {
                let name = def.name;
                assert!(names.insert(name), "{name} exists twice");
                assert_eq!(name.split('.').next(), Some(area), "{name}");
                let is_plain = |c: char| c.is_ascii_lowercase() || c == '.' || c == '_';
                assert!(name.chars().all(is_plain), "{name}");
                let is_known = |texts: &HashSet<String>| texts.contains(&title_id(name));
                assert!(
                    is_known(&texts) || is_known(&planned),
                    "{name} has no title"
                );
                assert!(!def.contexts.is_empty(), "{name} has no context");
                assert!(def.palette || def.menu.is_some(), "nothing leads to {name}");
                if let Some(menu) = def.menu {
                    let top = menu.path.first();
                    assert!(top.is_some_and(|top| menus::ALL.contains(top)), "{name}");
                }
            }
        }
        let app = texts("app");
        for menu in menus::ALL {
            assert!(app.contains(menu.0), "{} has no text", menu.0);
        }
    }

    #[test]
    fn commands_to_come_have_a_title_and_refuse() {
        let planned = texts("planned");
        assert!(planned.contains(NOT_YET.0));
        let mut bench = Bench::new(Mode::Browser);
        let mut names: HashSet<&str> = AREAS.into_iter().flatten().map(|def| def.name).collect();
        for def in media::COMMANDS.iter().copied().flatten() {
            let name = def.name;
            assert!(names.insert(name), "{name} exists twice");
            let area = name.split('.').next().unwrap_or_default();
            assert!(AREA_NAMES.contains(&area), "{name}");
            // The title goes to the file of its area when the command is built.
            let is_known =
                planned.contains(&title_id(name)) || texts(area).contains(&title_id(name));
            assert!(is_known, "{name} has no title");
            assert!(!def.contexts.is_empty(), "{name} has no context");
        }
        assert_eq!(
            bench.run(&Command::new("edit.draw")),
            Outcome::Refused(NOT_YET)
        );
    }

    #[test]
    fn commands_are_read_with_their_argument() {
        let quit = Command::new("app.quit");
        assert_eq!(parse(" app.quit "), Some(quit.clone()));
        let with_arg = Command {
            arg: Some("a b".into()),
            ..quit
        };
        assert_eq!(parse("app.quit  a b"), Some(with_arg.clone()));
        assert_eq!(parse(&with_arg.to_string()), Some(with_arg));
        assert_eq!(parse("app.explode"), None);
        assert_eq!(parse(""), None);
    }

    #[test]
    fn an_unknown_command_is_ignored() {
        let mut bench = Bench::new(Mode::Browser);
        assert_eq!(bench.run(&Command::new("app.explode")), Outcome::Ignored);
        assert_eq!(bench.run(&Command::new("app.quit")), Outcome::Done);
        assert_eq!(bench.requests, [Request::Quit]);
    }
}
