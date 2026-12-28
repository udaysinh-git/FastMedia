//! The menu of the viewer, and the zoom that is typed into the controller of a picture.

use crate::commands::{CommandCx, CommandDef, CommandState, Contexts, Outcome, not_yet};
use crate::redraw::Dirty;
use crate::state::Mode;
use crate::viewer::context;

pub(super) const COMMANDS: &[CommandDef] = &[
    CommandDef {
        run: |cx| {
            if cx.window.mode == Mode::Browser {
                return Outcome::Ignored;
            }
            cx.window.dirty |= Dirty::CHROME;
            context::open(&mut cx.window.viewer)
        },
        state: |_| CommandState::Enabled,
        ..not_yet("view.context_menu", Contexts::VIEWER)
    },
    // In percent.
    CommandDef {
        run: zoom_to,
        state: |_| CommandState::Enabled,
        ..not_yet("view.zoom_to", Contexts::IMAGE)
    },
];

fn zoom_to(cx: &mut CommandCx<'_>) -> Outcome {
    let percent = cx.arg.and_then(|arg| arg.trim().parse::<f64>().ok());
    let Some(percent) = percent.filter(|percent| *percent > 0.0 && percent.is_finite()) else {
        return Outcome::Ignored;
    };
    if cx.window.mode == Mode::Browser || !cx.window.viewer.has_picture() {
        return Outcome::Ignored;
    }
    let area = cx.viewport;
    let middle = [area.x + area.width / 2.0, area.y + area.height / 2.0];
    {
        let camera = &mut cx.window.viewer.stage.borrow_mut().camera;
        camera.pinch(percent / 100.0 / camera.zoom(), middle);
    }
    cx.window.viewer.zoom_shown(cx.now);
    cx.window.dirty |= Dirty::MEDIA | Dirty::CHROME;
    Outcome::Done
}
