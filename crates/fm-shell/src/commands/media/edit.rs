//! Changes to a picture and saving them. Batches 8 and 20 and row 79.

use fm_ui::{TextId, text_id};

use super::clip::has_picture;
use crate::commands::{
    CommandCx, CommandDef, CommandState, Contexts, Outcome, Repeat, StateCx, not_yet,
};
use crate::viewer::tools::{self, save};

const NO_PICTURE: TextId = text_id!("edit-no-picture");

const fn command(
    name: &'static str,
    contexts: Contexts,
    run: fn(&mut CommandCx<'_>) -> Outcome,
    state: fn(&StateCx<'_>) -> CommandState,
) -> CommandDef {
    CommandDef {
        name,
        contexts,
        repeat: Repeat::Ignored,
        menu: None,
        palette: true,
        run,
        state,
    }
}

pub(super) const COMMANDS: &[CommandDef] = &[
    command(
        "edit.save",
        Contexts::IMAGE,
        |cx| {
            // With the frame still open, what it shows is what the user wants.
            tools::apply(cx.window);
            save::save(cx.window, cx.engine)
        },
        has_picture,
    ),
    // The argument is `ratio` with a number from 0 for free to 5 for 16:9, or `angle` with degrees.
    command(
        "edit.crop",
        Contexts::IMAGE,
        |cx| {
            let done = match cx.arg {
                None => tools::toggle_crop(cx.window),
                Some(change) => tools::change_crop(cx.window, change),
            };
            if done {
                Outcome::Done
            } else {
                Outcome::Refused(NO_PICTURE)
            }
        },
        has_picture,
    ),
    command(
        "edit.apply",
        Contexts::TOOL,
        |cx| done(tools::apply(cx.window)),
        |_| CommandState::Enabled,
    ),
    command(
        "edit.discard",
        Contexts::IMAGE,
        |cx| done(tools::discard(cx.window)),
        has_picture,
    ),
    not_yet("edit.resize", Contexts::IMAGE),
    command(
        "edit.save_as",
        Contexts::IMAGE,
        |cx| {
            tools::apply(cx.window);
            save::save_as(cx.window, cx.engine)
        },
        has_picture,
    ),
    not_yet("edit.adjust", Contexts::IMAGE),
    not_yet("edit.draw", Contexts::IMAGE),
];

fn done(done: bool) -> Outcome {
    if done {
        Outcome::Done
    } else {
        Outcome::Ignored
    }
}
