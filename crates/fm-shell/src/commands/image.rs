//! Rotate, flip, pixel grid and transparency. Turns stay in memory until editing can save them.

use fm_core::Orientation;

use super::{
    CommandCx, CommandDef, CommandState, Contexts, MenuPath, Outcome, Repeat, StateCx, menus,
};
use crate::redraw::Dirty;
use crate::viewer::moves::{self, To};
use crate::viewer::tools::save;

const fn command(
    name: &'static str,
    group: u8,
    run: fn(&mut CommandCx<'_>) -> Outcome,
    state: fn(&StateCx<'_>) -> CommandState,
) -> CommandDef {
    CommandDef {
        name,
        contexts: Contexts::IMAGE,
        repeat: Repeat::Ignored,
        menu: Some(MenuPath {
            path: &[menus::IMAGE],
            group,
        }),
        palette: true,
        run,
        state,
    }
}

const fn turning(name: &'static str, run: fn(&mut CommandCx<'_>) -> Outcome) -> CommandDef {
    command(name, 0, run, |_| CommandState::Enabled)
}

pub const COMMANDS: &[CommandDef] = &[
    turning("image.rotate_left", |cx| turn(cx, Orientation::Rotate270)),
    turning("image.rotate_right", |cx| turn(cx, Orientation::Rotate90)),
    turning("image.flip_horizontal", |cx| turn(cx, Orientation::FlipH)),
    turning("image.flip_vertical", |cx| turn(cx, Orientation::FlipV)),
    CommandDef {
        repeat: Repeat::Allowed,
        ..command(
            "image.next_page",
            2,
            |cx| page(cx, To::Next),
            |_| CommandState::Enabled,
        )
    },
    CommandDef {
        repeat: Repeat::Allowed,
        ..command(
            "image.previous_page",
            2,
            |cx| page(cx, To::Previous),
            |_| CommandState::Enabled,
        )
    },
    command(
        "image.pixel_grid",
        1,
        |cx| {
            let mut stage = cx.window.viewer.stage.borrow_mut();
            stage.options.pixel_grid = !stage.options.pixel_grid;
            cx.window.dirty |= Dirty::MEDIA;
            Outcome::Done
        },
        |cx| CommandState::Checked(cx.window.viewer.stage.borrow().options.pixel_grid),
    ),
    command(
        "image.transparency",
        1,
        |cx| {
            let options = &mut cx.window.viewer.options;
            options.behind = options.behind.next();
            cx.window.dirty |= Dirty::MEDIA;
            Outcome::Done
        },
        |_| CommandState::Enabled,
    ),
];

fn page(cx: &mut CommandCx<'_>, to: To) -> Outcome {
    if moves::turn_page(cx.window, to, cx.now) {
        Outcome::Done
    } else {
        Outcome::Ignored
    }
}

fn turn(cx: &mut CommandCx<'_>, turn: Orientation) -> Outcome {
    if !cx.window.viewer.turn(turn) {
        return Outcome::Ignored;
    }
    save::turned(cx.window, cx.engine);
    cx.window.viewer.zoom_shown(cx.now);
    cx.window.dirty |= Dirty::MEDIA | Dirty::CHROME;
    Outcome::Done
}
