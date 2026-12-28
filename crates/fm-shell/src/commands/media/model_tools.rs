//! Lengths, parts and pictures of a model. Batches 10, 22 and 23 and row 80.

use fm_model::Unit;
use fm_ui::t;

use super::clip;
use crate::commands::model::{once, with};
use crate::commands::{CommandDef, CommandState, Contexts, Outcome, not_yet};
use crate::keep;
use crate::redraw::Dirty;
use crate::system::Reply;
use crate::viewer::model_shot;

pub(super) const COMMANDS: &[CommandDef] = &[
    CommandDef {
        state: |cx| {
            let stage = cx.window.viewer.model.stage();
            CommandState::Checked(stage.is_some_and(|stage| stage.look.camera.flat))
        },
        ..once("model.perspective", |cx| {
            let mut flat = false;
            let done = with(cx, |stage, _| {
                stage.switch_perspective();
                flat = stage.look.camera.flat;
            });
            if done == Outcome::Done {
                let text = if flat {
                    t!("model-parallel")
                } else {
                    t!("model-with-perspective")
                };
                cx.window.viewer.controls.tell(text, cx.now);
            }
            done
        })
    },
    CommandDef {
        state: |cx| {
            let stage = cx.window.viewer.model.stage();
            CommandState::Checked(stage.is_some_and(|stage| stage.turns))
        },
        ..once("model.turntable", |cx| {
            with(cx, |stage, _| stage.turns = !stage.turns)
        })
    },
    // The argument is `mm`, `cm`, `inch` or `m`. Without one it goes on to the next.
    once("model.unit", |cx| {
        let Some((now, folder)) = cx.window.viewer.model.stage().map(|stage| {
            let folder = stage.folder().map(str::to_owned);
            (stage.unit(), folder)
        }) else {
            return Outcome::Ignored;
        };
        let unit = match cx.arg {
            Some(word) => match Unit::named(word) {
                Some(unit) => unit,
                None => return Outcome::Ignored,
            },
            None => {
                let at = Unit::ALL.iter().position(|unit| Some(*unit) == now);
                Unit::ALL[at.map_or(0, |at| (at + 1) % Unit::ALL.len())]
            }
        };
        with(cx, |stage, _| stage.chosen = Some(unit));
        if let Some(folder) = folder {
            keep::change(|state| state.progress.choose_unit(&folder, unit.word()));
        }
        Outcome::Done
    }),
    once("model.save_view", |cx| {
        let Some(shot) = model_shot::take(cx.window, cx.viewport) else {
            return Outcome::Ignored;
        };
        let Some(folder) = clip::saved_folder(cx.window) else {
            return Outcome::Refused(clip::NO_FOLDER);
        };
        let name = t!("model-shot-name", name = shot.name.clone());
        let png = move || shot.png();
        clip::save(&Reply::to(cx.window), folder, name, "png", png)
    }),
    once("model.copy_view", |cx| {
        match model_shot::take(cx.window, cx.viewport) {
            Some(shot) => clip::copy(&Reply::to(cx.window), move || shot.pixels(), None),
            None => Outcome::Ignored,
        }
    }),
    CommandDef {
        state: |cx| {
            let stage = cx.window.viewer.model.stage();
            CommandState::Checked(stage.is_some_and(|stage| stage.measures))
        },
        ..once("model.measure", |cx| {
            let mut on = false;
            let done = with(cx, |stage, _| {
                stage.switch_measure();
                on = stage.measures;
            });
            if on {
                let text = t!("model-measure-help");
                cx.window.viewer.controls.tell(text, cx.now);
                cx.window.dirty |= Dirty::CHROME;
            }
            done
        })
    },
    not_yet("model.section", Contexts::MODEL),
    not_yet("model.parts", Contexts::MODEL),
    not_yet("model.hide_part", Contexts::MODEL),
    not_yet("model.show_parts", Contexts::MODEL),
    not_yet("model.check", Contexts::MODEL),
    not_yet("model.explode", Contexts::MODEL),
];
