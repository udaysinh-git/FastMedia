//! Next, previous, first, last item.

use super::{CommandCx, CommandDef, CommandState, Contexts, MenuPath, Outcome, Repeat, menus};
use crate::viewer::moves::{self, To};

const fn command(
    name: &'static str,
    group: u8,
    repeat: Repeat,
    run: fn(&mut CommandCx<'_>) -> Outcome,
) -> CommandDef {
    CommandDef {
        name,
        contexts: Contexts::VIEWER,
        repeat,
        menu: Some(MenuPath {
            path: &[menus::GO],
            group,
        }),
        palette: true,
        run,
        state: |_| CommandState::Enabled,
    }
}

pub const COMMANDS: &[CommandDef] = &[
    command("nav.next", 0, Repeat::Allowed, |cx| go(cx, To::Next)),
    command("nav.previous", 0, Repeat::Allowed, |cx| {
        go(cx, To::Previous)
    }),
    command("nav.first", 1, Repeat::Ignored, |cx| go(cx, To::First)),
    command("nav.last", 1, Repeat::Ignored, |cx| go(cx, To::Last)),
    // With the position in the set, counted from 0. The filmstrip calls it.
    CommandDef {
        menu: None,
        ..command("nav.go_to", 1, Repeat::Ignored, |cx| {
            let index = cx.arg.and_then(|arg| arg.trim().parse().ok());
            index.map_or(Outcome::Ignored, |index| {
                moves::go_to(cx.window, cx.engine, index, cx.now)
            })
        })
    },
];

fn go(cx: &mut CommandCx<'_>, to: To) -> Outcome {
    let is_repeat = cx.window.viewer.is_repeat;
    moves::go(cx.window, cx.engine, to, cx.now, is_repeat)
}

#[cfg(test)]
mod tests {
    use crate::commands::tests::Bench;
    use crate::commands::{Command, Outcome};
    use crate::state::{Mode, Origin};

    #[test]
    fn the_browser_has_no_next_item() {
        let next = Command::new("nav.next");
        assert_eq!(Bench::new(Mode::Browser).run(&next), Outcome::Ignored);
        let from = Origin::System;
        let mut bench = Bench::new(Mode::Viewer { from });
        // Waits for the folder, which nobody has opened yet.
        assert_eq!(bench.run(&next), Outcome::Done);
    }
}
