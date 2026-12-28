//! Animated pictures.

use fm_canvas::FramePlayer;
use fm_ui::t;

use crate::commands::{CommandCx, CommandDef, CommandState, Contexts, Outcome, Repeat, not_yet};
use crate::redraw::Dirty;
use crate::viewer::speed_text;

/// As for films.
const STEP: f64 = 1.1;

const fn command(name: &'static str, run: fn(&mut CommandCx<'_>) -> Outcome) -> CommandDef {
    CommandDef {
        name,
        contexts: Contexts::IMAGE,
        repeat: Repeat::Ignored,
        menu: None,
        palette: true,
        run,
        state: |_| CommandState::Enabled,
    }
}

const fn held(name: &'static str, run: fn(&mut CommandCx<'_>) -> Outcome) -> CommandDef {
    CommandDef {
        repeat: Repeat::Allowed,
        ..command(name, run)
    }
}

pub(super) const COMMANDS: &[CommandDef] = &[
    command("image.pause_animation", |cx| with(cx, FramePlayer::toggle)),
    // Both can have a number of frames.
    held("image.previous_frame", |cx| step(cx, -1.0)),
    held("image.next_frame", |cx| step(cx, 1.0)),
    held("image.slower", |cx| change_speed(cx, |speed| speed / STEP)),
    held("image.faster", |cx| change_speed(cx, |speed| speed * STEP)),
    // 1 is the speed of the file.
    command("image.set_speed", |cx| match number(cx) {
        Some(speed) => with(cx, |player| player.set_speed(speed)),
        None => Outcome::Ignored,
    }),
    // Counted from 1.
    command("image.show_frame", |cx| match number(cx) {
        Some(frame) => with(cx, |player| player.show((frame as u32).saturating_sub(1))),
        None => Outcome::Ignored,
    }),
    // Waits for pictures on the clipboard, see batch 6.
    not_yet("image.copy_frame", Contexts::IMAGE),
];

fn number(cx: &CommandCx<'_>) -> Option<f64> {
    let number: f64 = cx.arg?.trim().parse().ok()?;
    number.is_finite().then_some(number)
}

fn with(cx: &mut CommandCx<'_>, change: impl FnOnce(&mut FramePlayer)) -> Outcome {
    let mut stage = cx.window.viewer.stage.borrow_mut();
    // A file with one frame has a player too, but nothing to play.
    let player = stage.frames.as_mut();
    let Some(player) = player.filter(|player| player.position().1 != Some(1)) else {
        return Outcome::Ignored;
    };
    change(player);
    cx.window.dirty |= Dirty::MEDIA | Dirty::CHROME;
    Outcome::Done
}

fn step(cx: &mut CommandCx<'_>, way: f64) -> Outcome {
    let by = (number(cx).unwrap_or(1.0) * way).round() as i64;
    with(cx, |player| player.step(by))
}

fn change_speed(cx: &mut CommandCx<'_>, change: fn(f64) -> f64) -> Outcome {
    let mut speed = 1.0;
    let done = with(cx, |player| {
        player.set_speed(change(player.speed()));
        speed = player.speed();
    });
    if done == Outcome::Done {
        let text = t!("playback-speed-now", value = speed_text(speed));
        cx.window.viewer.controls.tell(text, cx.now);
    }
    done
}
