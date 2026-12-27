//! What the router makes of a key that has more to say than one command: several commands of which
//! the first that applies runs, a key that repeats, and its release. They travel through the same
//! queue as commands, so their order is kept. No key file can name them.

use super::keymap::Bound;
use crate::commands::{self, Command, CommandCx, CommandId, Outcome};
use crate::media::{Handled, ViewCx};
use crate::redraw::Dirty;
use crate::state::WindowState;

const FIRST: CommandId = CommandId("(first)");
const REPEAT: CommandId = CommandId("(repeat)");
const RELEASE: CommandId = CommandId("(release)");

/// Runs the first of the commands that applies. `None` for no command.
pub(super) fn first(found: &[&Bound]) -> Option<Command> {
    match found {
        [] => None,
        [one] => Some(one.command.clone()),
        several => Some(list(FIRST, several)),
    }
}

/// The same for a key that is held, which `WindowState::held` then tells.
pub(super) fn repeat(found: &[&Bound]) -> Command {
    list(REPEAT, found)
}

/// The held key was released.
pub(super) fn release() -> Command {
    Command {
        id: RELEASE,
        arg: None,
    }
}

fn list(id: CommandId, found: &[&Bound]) -> Command {
    let lines: Vec<_> = found.iter().map(|one| one.command.to_string()).collect();
    Command {
        id,
        arg: Some(lines.join("\n").into()),
    }
}

/// `None` when `command` is an ordinary command.
pub(crate) fn run(command: &Command, cx: &mut CommandCx<'_>) -> Option<Outcome> {
    let list = command.arg.as_deref().unwrap_or_default();
    match command.id {
        FIRST => Some(run_first(list, cx).1),
        REPEAT => {
            cx.window.viewer.is_repeat = true;
            let (id, outcome) = run_first(list, cx);
            cx.window.viewer.is_repeat = false;
            let held = id.filter(|_| outcome == Outcome::Done);
            hold(cx.window, held);
            Some(outcome)
        }
        RELEASE => {
            hold(cx.window, None);
            Some(Outcome::Done)
        }
        _ => None,
    }
}

fn hold(window: &mut WindowState, held: Option<CommandId>) {
    if window.held != held {
        window.held = held;
        // The engine learns it with the demand of the next frame.
        window.dirty |= Dirty::MEDIA;
    }
}

fn run_first(list: &str, cx: &mut CommandCx<'_>) -> (Option<CommandId>, Outcome) {
    for command in list.lines().filter_map(commands::parse) {
        let mut outcome = commands::run(
            &command,
            &mut CommandCx {
                engine: cx.engine,
                window: cx.window,
                arg: command.arg.as_deref(),
                viewport: cx.viewport,
                scale: cx.scale,
                now: cx.now,
                commands: cx.commands,
                requests: cx.requests,
            },
        );
        if outcome == Outcome::Ignored && ask_view(&command, cx) == Handled::Yes {
            outcome = Outcome::Done;
        }
        if outcome != Outcome::Ignored {
            return (Some(command.id), outcome);
        }
    }
    (None, Outcome::Ignored)
}

/// The window does this for ordinary commands. Here the answer decides about the next one.
fn ask_view(command: &Command, cx: &mut CommandCx<'_>) -> Handled {
    let WindowState { viewer, dirty, .. } = &mut *cx.window;
    let Some(view) = &mut viewer.view else {
        return Handled::No;
    };
    view.command(
        command,
        &mut ViewCx {
            engine: cx.engine,
            viewport: cx.viewport,
            scale: cx.scale,
            now: cx.now,
            dirty,
            commands: cx.commands,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::Request;
    use crate::commands::tests::Bench;
    use crate::state::Mode;

    fn step(id: CommandId, lines: &str) -> Command {
        Command {
            id,
            arg: Some(lines.into()),
        }
    }

    #[test]
    fn the_first_command_that_applies_runs() {
        let mut bench = Bench::new(Mode::Browser);
        // Esc has nothing to do in the browser.
        let command = step(FIRST, "window.back\napp.new_window\napp.quit");
        assert_eq!(bench.run(&command), Outcome::Done);
        assert_eq!(bench.requests, [Request::NewWindow]);
        assert_eq!(bench.run(&step(FIRST, "window.back")), Outcome::Ignored);
    }

    #[test]
    fn the_state_tells_which_command_is_held() {
        let mut bench = Bench::new(Mode::Browser);
        bench.window.dirty = Dirty::empty();
        bench.run(&step(REPEAT, "window.back\napp.new_window"));
        assert_eq!(bench.window.held, Some(CommandId("app.new_window")));
        assert_eq!(bench.window.dirty, Dirty::MEDIA);

        bench.window.dirty = Dirty::empty();
        bench.run(&release());
        assert_eq!(bench.window.held, None);
        assert_eq!(bench.window.dirty, Dirty::MEDIA, "the engine has to know");

        bench.window.dirty = Dirty::empty();
        bench.run(&release());
        assert_eq!(bench.window.dirty, Dirty::empty());
    }

    #[test]
    fn a_command_that_no_longer_applies_is_not_held() {
        let mut bench = Bench::new(Mode::Browser);
        bench.window.held = Some(CommandId("nav.next"));
        bench.run(&step(REPEAT, "window.back"));
        assert_eq!(bench.window.held, None);
    }
}
