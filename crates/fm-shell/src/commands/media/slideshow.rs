//! Start, stop, pause and the time for a picture. The slideshow is in `viewer/slideshow.rs`.

use crate::commands::{CommandCx, CommandDef, CommandState, Contexts, Outcome, Repeat, Request};
use crate::viewer::slideshow;

pub(super) const COMMANDS: &[CommandDef] = &[
    // Starts it, and stops the one that runs.
    CommandDef {
        state: |cx| CommandState::Checked(slideshow::is_on(cx.window)),
        ..command("view.slideshow", Contexts::VIEWER, |cx| {
            let on = slideshow::toggle(cx.window);
            if on != cx.window.full_screen {
                cx.window.full_screen = on;
                cx.requests.push(Request::SetFullScreen(on));
            }
            Outcome::Done
        })
    },
    command("view.slideshow_next", Contexts::SLIDESHOW, |cx| {
        slideshow::skip(cx.window)
    }),
    command("view.slideshow_pause", Contexts::SLIDESHOW, |cx| {
        slideshow::pause(cx.window, cx.now)
    }),
    // With a number of steps. Below zero is shorter.
    CommandDef {
        repeat: Repeat::Allowed,
        ..command("view.slideshow_seconds", Contexts::SLIDESHOW, |cx| {
            let steps = cx.arg.map_or(Some(1), |arg| arg.trim().parse().ok());
            steps.map_or(Outcome::Ignored, |steps| {
                slideshow::change_seconds(cx.window, steps, cx.now)
            })
        })
    },
];

const fn command(
    name: &'static str,
    contexts: Contexts,
    run: fn(&mut CommandCx<'_>) -> Outcome,
) -> CommandDef {
    CommandDef {
        name,
        contexts,
        repeat: Repeat::Ignored,
        menu: None,
        palette: true,
        run,
        state: |_| CommandState::Enabled,
    }
}

#[cfg(test)]
mod tests {
    use crate::commands::tests::Bench;
    use crate::commands::{Command, Outcome, Request};
    use crate::state::{Mode, Origin};

    #[test]
    fn the_window_is_as_it_was_after_a_slideshow() {
        let from = Origin::System;
        let mut bench = Bench::new(Mode::Viewer { from });
        let toggle = Command::new("view.slideshow");
        let next = Command::new("view.slideshow_next");
        assert_eq!(bench.run(&next), Outcome::Ignored);
        bench.run(&toggle);
        assert_eq!(bench.run(&next), Outcome::Done);
        bench.run(&toggle);
        let [on, off] = [true, false].map(Request::SetFullScreen);
        assert_eq!(bench.requests, [on, off]);
        bench.requests.clear();
        bench.window.full_screen = true;
        bench.run(&toggle);
        bench.run(&toggle);
        assert_eq!(bench.requests, []);
        assert!(bench.window.full_screen);
    }
}
