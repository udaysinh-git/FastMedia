//! Animations of a model. Batch 11.

use fm_ui::{TextId, text_id};

use crate::commands::{CommandCx, CommandDef, CommandState, Contexts, Outcome, Repeat, StateCx};
use crate::redraw::Dirty;
use crate::viewer::model_clips::Player;

const NO_CLIPS: TextId = text_id!("model-no-clips");

pub(super) const COMMANDS: &[CommandDef] = &[
    shown("model.play", |cx| {
        with(cx, |player, _| {
            player.toggle();
            true
        })
    }),
    shown("model.next_clip", |cx| go(cx, true)),
    shown("model.previous_clip", |cx| go(cx, false)),
    CommandDef {
        state: |cx| match state(cx) {
            CommandState::Enabled => {
                let stage = cx.window.viewer.model.stage();
                let player = stage.as_ref().and_then(|stage| stage.player.as_ref());
                CommandState::Checked(player.is_some_and(|player| player.repeats))
            }
            other => other,
        },
        ..shown("model.repeat_clip", |cx| {
            with(cx, |player, _| {
                player.repeats = !player.repeats;
                true
            })
        })
    },
    // The number of a clip, from 1.
    inner("model.clip", |cx| {
        with(cx, |player, arg| {
            let number = arg.and_then(|arg| arg.parse::<usize>().ok());
            number.is_some_and(|number| number > 0 && player.choose(number - 1))
        })
    }),
    // The others take a number, of seconds or as a factor.
    inner("model.clip_speed", |cx| {
        number(cx, |player, speed| player.speed = speed.clamp(0.01, 10.0))
    }),
    inner("model.seek_to", |cx| {
        number(cx, |player, to| player.seek(to))
    }),
    inner("model.seek", |cx| {
        number(cx, |player, by| player.seek(player.seconds() + by))
    }),
];

const fn shown(name: &'static str, run: fn(&mut CommandCx<'_>) -> Outcome) -> CommandDef {
    CommandDef {
        name,
        contexts: Contexts::MODEL,
        repeat: Repeat::Ignored,
        menu: None,
        palette: true,
        run,
        state,
    }
}

/// For the bar and for scripts.
const fn inner(name: &'static str, run: fn(&mut CommandCx<'_>) -> Outcome) -> CommandDef {
    CommandDef {
        palette: false,
        repeat: Repeat::Allowed,
        ..shown(name, run)
    }
}

fn state(cx: &StateCx<'_>) -> CommandState {
    let stage = cx.window.viewer.model.stage();
    if stage.is_some_and(|stage| stage.player.is_some()) {
        CommandState::Enabled
    } else {
        CommandState::Disabled(NO_CLIPS)
    }
}

/// `change` returns false for an argument that makes no sense.
fn with(cx: &mut CommandCx<'_>, change: impl FnOnce(&mut Player, Option<&str>) -> bool) -> Outcome {
    let is_done = {
        let Some(mut stage) = cx.window.viewer.model.stage() else {
            return Outcome::Ignored;
        };
        let Some(player) = &mut stage.player else {
            return Outcome::Refused(NO_CLIPS);
        };
        change(player, cx.arg)
    };
    if !is_done {
        return Outcome::Ignored;
    }
    cx.window.dirty |= Dirty::MEDIA | Dirty::CHROME;
    Outcome::Done
}

fn number(cx: &mut CommandCx<'_>, change: impl FnOnce(&mut Player, f32)) -> Outcome {
    with(cx, |player, arg| {
        let number = arg.and_then(|arg| arg.parse::<f32>().ok());
        let number = number.filter(|number| number.is_finite());
        number.map(|number| change(player, number)).is_some()
    })
}

fn go(cx: &mut CommandCx<'_>, forward: bool) -> Outcome {
    let mut text = String::new();
    let done = with(cx, |player, _| {
        player.go(forward);
        text = player.told();
        true
    });
    if done == Outcome::Done {
        cx.window.viewer.controls.tell(text, cx.now);
    }
    done
}
