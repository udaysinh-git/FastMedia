//! Camera and shading of 3D and panorama views. The model is in `viewer/model.rs`.

use super::CommandDef;

#[cfg(not(feature = "model3d"))]
pub const COMMANDS: &[CommandDef] = &[];

#[cfg(feature = "model3d")]
pub const COMMANDS: &[CommandDef] = models::COMMANDS;

#[cfg(feature = "model3d")]
pub(super) use models::{once, with};

#[cfg(feature = "model3d")]
mod models {
    use fm_3d::Look;

    use crate::commands::{
        CommandCx, CommandDef, CommandState, Contexts, Outcome, Repeat, StateCx,
    };
    use crate::redraw::Dirty;
    use crate::viewer::model::{ModelStage, light_named, shading_named};

    /// Degrees of one press of an arrow key.
    const TURN: f32 = 15.0;
    /// Logical pixels.
    const PAN: f32 = 80.0;

    const fn command(
        name: &'static str,
        repeat: Repeat,
        run: fn(&mut CommandCx<'_>) -> Outcome,
    ) -> CommandDef {
        CommandDef {
            name,
            contexts: Contexts::MODEL,
            repeat,
            menu: None,
            palette: true,
            run,
            state: |_| CommandState::Enabled,
        }
    }

    pub(crate) const fn once(
        name: &'static str,
        run: fn(&mut CommandCx<'_>) -> Outcome,
    ) -> CommandDef {
        command(name, Repeat::Ignored, run)
    }

    const fn held(name: &'static str, run: fn(&mut CommandCx<'_>) -> Outcome) -> CommandDef {
        command(name, Repeat::Allowed, run)
    }

    pub const COMMANDS: &[CommandDef] = &[
        // Both take `right`, `left`, `up` or `down`.
        held("model.turn", |cx| {
            let Some([x, y]) = side(cx.arg) else {
                return Outcome::Ignored;
            };
            let turn = TURN.to_radians();
            // The camera goes the way of the arrow.
            with(cx, |stage, _| {
                stage.move_camera(|camera| camera.turn_by(x * turn, y * turn));
            })
        }),
        held("model.pan", |cx| {
            let Some([x, y]) = side(cx.arg) else {
                return Outcome::Ignored;
            };
            let step = PAN * cx.scale;
            with(cx, |stage, cx| {
                let way = [x * step, -y * step];
                stage.move_camera(|camera| camera.pan(way.into(), cx.viewport.height));
            })
        }),
        held("model.closer", |cx| dolly(cx, 1.0)),
        held("model.farther", |cx| dolly(cx, -1.0)),
        // Takes `front`, `back`, `right`, `left`, `top` or `bottom`.
        once("model.view", |cx| {
            let [yaw, pitch]: [f32; 2] = match cx.arg {
                Some("front") => [0.0, 0.0],
                Some("back") => [180.0, 0.0],
                Some("right") => [90.0, 0.0],
                Some("left") => [-90.0, 0.0],
                Some("top") => [0.0, 90.0],
                Some("bottom") => [0.0, -90.0],
                _ => return Outcome::Ignored,
            };
            with(cx, |stage, cx| {
                stage.view_from(yaw.to_radians(), pitch.to_radians(), cx.viewport);
            })
        }),
        once("model.frame_part", |cx| {
            let area = cx.viewport;
            let middle = [area.x + area.width / 2.0, area.y + area.height / 2.0];
            let at = cx.window.viewer.anchor.unwrap_or(middle);
            with(cx, |stage, cx| stage.frame_part(at, cx.viewport))
        }),
        once("model.reset", |cx| {
            with(cx, |stage, cx| stage.reset(cx.viewport))
        }),
        // Both take a word of their setting, and without one go on to the next.
        once("model.shading", |cx| {
            let wanted = cx.arg.map(shading_named);
            if wanted == Some(None) {
                return Outcome::Ignored;
            }
            change(cx, |look| {
                look.shading = wanted.flatten().unwrap_or(look.shading.next());
            })
        }),
        once("model.environment", |cx| {
            let wanted = cx.arg.map(light_named);
            if wanted == Some(None) {
                return Outcome::Ignored;
            }
            change(cx, |look| {
                look.lighting = wanted.flatten().unwrap_or(look.lighting.next());
            })
        }),
        CommandDef {
            state: |cx| is(cx, |look| look.wireframe),
            ..once("model.wireframe", |cx| {
                change(cx, |look| look.wireframe = !look.wireframe)
            })
        },
        CommandDef {
            state: |cx| is(cx, |look| look.grid),
            ..once("model.ground_grid", |cx| {
                change(cx, |look| look.grid = !look.grid)
            })
        },
        once("model.up_axis", |cx| {
            with(cx, |stage, cx| stage.switch_up_axis(cx.viewport))
        }),
    ];

    /// To the right and up.
    fn side(arg: Option<&str>) -> Option<[f32; 2]> {
        match arg? {
            "right" => Some([1.0, 0.0]),
            "left" => Some([-1.0, 0.0]),
            "up" => Some([0.0, 1.0]),
            "down" => Some([0.0, -1.0]),
            _ => None,
        }
    }

    pub(crate) fn with(
        cx: &mut CommandCx<'_>,
        change: impl FnOnce(&mut ModelStage, &CommandCx<'_>),
    ) -> Outcome {
        {
            let Some(mut stage) = cx.window.viewer.model.stage() else {
                return Outcome::Ignored;
            };
            change(&mut stage, cx);
        }
        // The bar shows it too.
        cx.window.dirty |= Dirty::MEDIA | Dirty::CHROME;
        Outcome::Done
    }

    fn change(cx: &mut CommandCx<'_>, change: impl FnOnce(&mut Look)) -> Outcome {
        with(cx, |stage, _| change(&mut stage.look))
    }

    fn dolly(cx: &mut CommandCx<'_>, notches: f32) -> Outcome {
        let at = cx.window.viewer.anchor;
        with(cx, |stage, cx| stage.dolly(notches, at, cx.viewport))
    }

    fn is(cx: &StateCx<'_>, ask: fn(&Look) -> bool) -> CommandState {
        let stage = cx.window.viewer.model.stage();
        CommandState::Checked(stage.is_some_and(|stage| ask(&stage.look)))
    }
}
