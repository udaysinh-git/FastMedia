//! Zoom, pan, fit, status line and strip.

use fm_canvas::FitMode;
use fm_core::tune;
use fm_engine::Command as EngineCommand;
use fm_ui::edge::Side as Panel;

use super::{
    CommandCx, CommandDef, CommandState, Contexts, MenuPath, Outcome, Repeat, StateCx, menus,
};
use crate::redraw::Dirty;
use crate::state::Mode;
use crate::viewer::{Camera, PAN, Side, edges, notch};

/// Logical pixels of one press of an arrow key. A held key goes on evenly.
const PAN_STEP: f32 = 80.0;

const fn command(
    name: &'static str,
    contexts: Contexts,
    group: u8,
    repeat: Repeat,
    run: fn(&mut CommandCx<'_>) -> Outcome,
    state: fn(&StateCx<'_>) -> CommandState,
) -> CommandDef {
    CommandDef {
        name,
        contexts,
        repeat,
        menu: Some(MenuPath {
            path: &[menus::VIEW],
            group,
        }),
        palette: true,
        run,
        state,
    }
}

const fn fitting(
    name: &'static str,
    run: fn(&mut CommandCx<'_>) -> Outcome,
    state: fn(&StateCx<'_>) -> CommandState,
) -> CommandDef {
    command(name, Contexts::VIEWER, 1, Repeat::Ignored, run, state)
}

fn enabled(_: &StateCx<'_>) -> CommandState {
    CommandState::Enabled
}

pub const COMMANDS: &[CommandDef] = &[
    command(
        "view.zoom_in",
        Contexts::VIEWER,
        0,
        Repeat::Allowed,
        |cx| zoom(cx, notch()),
        enabled,
    ),
    command(
        "view.zoom_out",
        Contexts::VIEWER,
        0,
        Repeat::Allowed,
        |cx| zoom(cx, 1.0 / notch()),
        enabled,
    ),
    fitting(
        "view.fit.actual",
        |cx| fit(cx, FitMode::Actual),
        |cx| is(cx, FitMode::Actual),
    ),
    fitting(
        "view.fit.shrink",
        |cx| fit(cx, FitMode::Shrink),
        |cx| is(cx, FitMode::Shrink),
    ),
    fitting(
        "view.fit.all",
        |cx| fit(cx, FitMode::All),
        |cx| is(cx, FitMode::All),
    ),
    fitting(
        "view.fit.fill",
        |cx| fit(cx, FitMode::Fill),
        |cx| is(cx, FitMode::Fill),
    ),
    fitting(
        "view.fit.width",
        |cx| fit(cx, FitMode::Width),
        |cx| is(cx, FitMode::Width),
    ),
    fitting(
        "view.fit.height",
        |cx| fit(cx, FitMode::Height),
        |cx| is(cx, FitMode::Height),
    ),
    fitting(
        "view.toggle_actual",
        |cx| change(cx, Camera::toggle_actual),
        enabled,
    ),
    command(
        "view.zoom_lock",
        Contexts::VIEWER,
        2,
        Repeat::Ignored,
        |cx| {
            let mut stage = cx.window.viewer.stage.borrow_mut();
            stage.camera.lock = !stage.camera.lock;
            cx.window.dirty |= Dirty::CHROME;
            Outcome::Done
        },
        |cx| CommandState::Checked(cx.window.viewer.stage.borrow().camera.lock),
    ),
    command(
        "view.browser",
        Contexts::VIEWER,
        3,
        Repeat::Ignored,
        super::browse::show_folder,
        enabled,
    ),
    // The arrows ask it first and go on to the next item when the picture fits.
    CommandDef {
        name: PAN.0,
        contexts: Contexts::IMAGE,
        repeat: Repeat::Allowed,
        menu: None,
        palette: true,
        run: |cx| pan(cx, false),
        state: enabled,
    },
    CommandDef {
        name: "view.pan_page",
        contexts: Contexts::IMAGE,
        repeat: Repeat::Allowed,
        menu: None,
        palette: true,
        run: |cx| pan(cx, true),
        state: enabled,
    },
    command(
        "view.status",
        Contexts::VIEWER,
        3,
        Repeat::Ignored,
        |cx| {
            // Seen in full screen only, and a change that nobody sees would surprise later.
            if !cx.window.full_screen {
                return Outcome::Ignored;
            }
            let options = &mut cx.window.viewer.options;
            options.status = options.status.next();
            cx.window.dirty |= Dirty::CHROME;
            Outcome::Done
        },
        enabled,
    ),
    // With `show` it comes for a moment, as after a click on a film.
    command(
        "view.controller",
        Contexts::VIEWER,
        3,
        Repeat::Ignored,
        |cx| {
            let controls = &mut cx.window.viewer.controls;
            match cx.arg {
                Some("show") => controls.call(cx.now),
                _ => controls.toggle(),
            }
            cx.window.dirty |= Dirty::CHROME;
            Outcome::Done
        },
        |cx| CommandState::Checked(cx.window.viewer.controls.is_pinned()),
    ),
    toggling(
        "view.info",
        |cx| toggle(cx, Panel::Right),
        |cx| is_open(cx, Panel::Right),
    ),
    toggling(
        "view.filmstrip",
        |cx| toggle(cx, Panel::Top),
        |cx| is_open(cx, Panel::Top),
    ),
    toggling(
        "view.tools",
        |cx| toggle(cx, Panel::Left),
        |cx| is_open(cx, Panel::Left),
    ),
    // With the name of a panel: `filmstrip`, `tools` or `info`.
    CommandDef {
        name: "view.pin_panel",
        contexts: Contexts::VIEWER,
        repeat: Repeat::Ignored,
        menu: None,
        palette: true,
        run: |cx| {
            let Some(side) = cx.arg.and_then(edges::parse) else {
                return Outcome::Ignored;
            };
            cx.window.viewer.panels.edges.toggle_pin(side);
            cx.window.dirty |= Dirty::CHROME | Dirty::MEDIA;
            Outcome::Done
        },
        state: enabled,
    },
    command(
        "view.strip",
        Contexts::VIEWER,
        3,
        Repeat::Ignored,
        |cx| {
            let options = &mut cx.window.viewer.options;
            options.strip = !options.strip;
            cx.window.dirty |= Dirty::GEOMETRY | Dirty::MEDIA;
            Outcome::Done
        },
        |cx| CommandState::Checked(cx.window.viewer.options.strip),
    ),
    command(
        "view.canvas_color",
        Contexts::VIEWER,
        3,
        Repeat::Ignored,
        |cx| {
            let options = &mut cx.window.viewer.options;
            options.canvas = options.canvas.next();
            cx.window.dirty |= Dirty::DISPLAY | Dirty::MEDIA;
            Outcome::Done
        },
        enabled,
    ),
    command(
        "view.reload",
        Contexts::VIEWER,
        4,
        Repeat::Ignored,
        |cx| {
            let Some(set) = cx.window.set else {
                return Outcome::Ignored;
            };
            #[cfg(feature = "video")]
            cx.window.viewer.film.try_again();
            cx.engine.send(EngineCommand::Refresh { set });
            cx.window.dirty |= Dirty::CHROME;
            Outcome::Done
        },
        enabled,
    ),
];

const fn toggling(
    name: &'static str,
    run: fn(&mut CommandCx<'_>) -> Outcome,
    state: fn(&StateCx<'_>) -> CommandState,
) -> CommandDef {
    command(name, Contexts::VIEWER, 3, Repeat::Ignored, run, state)
}

fn toggle(cx: &mut CommandCx<'_>, side: Panel) -> Outcome {
    cx.window.viewer.panels.edges.toggle(side);
    cx.window.dirty |= Dirty::CHROME | Dirty::MEDIA;
    Outcome::Done
}

fn is_open(cx: &StateCx<'_>, side: Panel) -> CommandState {
    CommandState::Checked(cx.window.viewer.panels.edges.is_open(side))
}

fn is(cx: &StateCx<'_>, mode: FitMode) -> CommandState {
    CommandState::Checked(cx.window.viewer.stage.borrow().camera.fit() == mode)
}

/// Changes the camera when there is a picture, and lets the movement run.
fn change(cx: &mut CommandCx<'_>, change: impl FnOnce(&mut Camera)) -> Outcome {
    if cx.window.mode == Mode::Browser || !cx.window.viewer.has_picture() {
        return Outcome::Ignored;
    }
    change(&mut cx.window.viewer.stage.borrow_mut().camera);
    cx.window.viewer.zoom_shown(cx.now);
    cx.window.dirty |= Dirty::FLIGHT | Dirty::MEDIA | Dirty::CHROME;
    Outcome::Done
}

fn fit(cx: &mut CommandCx<'_>, mode: FitMode) -> Outcome {
    change(cx, |camera| camera.set_fit(mode))
}

fn zoom(cx: &mut CommandCx<'_>, factor: f64) -> Outcome {
    let at = cx.window.viewer.anchor;
    let at = at.filter(|_| tune::ZOOM_AT.choice() == 0);
    change(cx, |camera| camera.zoom_step(factor, at))
}

fn pan(cx: &mut CommandCx<'_>, by_page: bool) -> Outcome {
    let Some(side) = Side::parse(cx.arg) else {
        return Outcome::Ignored;
    };
    let viewer = &mut cx.window.viewer;
    if !viewer.has_picture() {
        return Outcome::Ignored;
    }
    let mut stage = viewer.stage.borrow_mut();
    let camera = &mut stage.camera;
    if !camera.can_pan(side) {
        return Outcome::Ignored;
    }
    viewer.pan = Some(side);
    // While the key is held, each frame moves the picture.
    if by_page || !viewer.is_repeat {
        let distance = if by_page {
            camera.page(side)
        } else {
            PAN_STEP * cx.scale
        };
        camera.pan(side, distance, true);
    }
    cx.window.dirty |= Dirty::FLIGHT | Dirty::MEDIA;
    Outcome::Done
}

#[cfg(test)]
mod tests {
    use crate::commands::tests::Bench;
    use crate::commands::{Command, Outcome};
    use crate::state::{Mode, Origin};

    #[test]
    fn without_a_picture_nothing_zooms_and_the_arrows_go_on() {
        let from = Origin::System;
        let mut bench = Bench::new(Mode::Viewer { from });
        for name in ["view.zoom_in", "view.fit.all", "view.toggle_actual"] {
            assert_eq!(bench.run(&Command::new(name)), Outcome::Ignored, "{name}");
        }
        let pan = crate::commands::parse("view.pan right").unwrap();
        assert_eq!(bench.run(&pan), Outcome::Ignored);
    }

    #[test]
    fn choices_change_without_a_picture() {
        let from = Origin::System;
        let mut bench = Bench::new(Mode::Viewer { from });
        assert!(bench.window.viewer.options.strip);
        bench.run(&Command::new("view.strip"));
        assert!(!bench.window.viewer.options.strip);
        bench.run(&Command::new("view.zoom_lock"));
        assert!(bench.window.viewer.stage.borrow().camera.lock);
    }
}
