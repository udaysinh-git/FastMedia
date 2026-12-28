//! Play, seek, volume, tracks. The player is in `viewer/video.rs`, and each file here has the
//! commands of one topic. Those with a number take it as their argument. Seconds may have decimals,
//! volumes are in percent.

use super::CommandDef;

#[cfg(not(feature = "video"))]
pub const COMMANDS: &[CommandDef] = &[];

#[cfg(feature = "video")]
pub const COMMANDS: &[CommandDef] = films::ALL;

#[cfg(feature = "video")]
mod marks;
pub(crate) use marks::BUFFERED;
#[cfg(feature = "video")]
mod picture;
#[cfg(feature = "video")]
mod play;
#[cfg(feature = "video")]
mod queue;
#[cfg(feature = "video")]
mod sound;
#[cfg(feature = "video")]
mod subtitles;

#[cfg(feature = "video")]
use films::{held, needs, once, order, say, with};
#[cfg(feature = "video")]
pub(crate) use films::{properties, watched};
#[cfg(feature = "video")]
pub(crate) use sound::{Device, devices};
#[cfg(feature = "video")]
pub(crate) use subtitles::{FONT, NO_BOX};

#[cfg(feature = "video")]
mod films {
    use fm_config::Settings;
    use fm_core::tune;
    use fm_video::Command as Order;

    use super::{marks, picture, play, queue, sound, subtitles};
    use crate::commands::{CommandCx, CommandDef, CommandState, Contexts, Outcome, Repeat};
    use crate::redraw::Dirty;
    use crate::viewer::controls::Readout;

    /// In the order of the palette.
    const TOPICS: [&[CommandDef]; 6] = [
        play::COMMANDS,
        marks::COMMANDS,
        sound::COMMANDS,
        subtitles::COMMANDS,
        picture::COMMANDS,
        queue::COMMANDS,
    ];

    pub const ALL: &[CommandDef] = &joined::<{ count() }>();

    const fn count() -> usize {
        let (mut count, mut topic) = (0, 0);
        while topic < TOPICS.len() {
            count += TOPICS[topic].len();
            topic += 1;
        }
        count
    }

    const fn joined<const COUNT: usize>() -> [CommandDef; COUNT] {
        let mut all = [play::COMMANDS[0]; COUNT];
        let (mut count, mut topic) = (0, 0);
        while topic < TOPICS.len() {
            let mut index = 0;
            while index < TOPICS[topic].len() {
                all[count] = TOPICS[topic][index];
                count += 1;
                index += 1;
            }
            topic += 1;
        }
        all
    }

    /// What the settings mean for mpv. The viewer sends what has changed to a running player, and
    /// gives all of it to one that starts.
    pub fn properties(settings: &Settings) -> Vec<(&'static str, String)> {
        let topics = [
            sound::properties,
            subtitles::properties,
            picture::properties,
        ];
        topics.iter().flat_map(|topic| topic(settings)).collect()
    }

    /// The names for `fm_video::Options::watch`.
    pub fn watched() -> Vec<&'static str> {
        [
            sound::WATCHED,
            subtitles::WATCHED,
            picture::WATCHED,
            marks::WATCHED,
        ]
        .concat()
    }

    const fn command(
        name: &'static str,
        repeat: Repeat,
        run: fn(&mut CommandCx<'_>) -> Outcome,
    ) -> CommandDef {
        CommandDef {
            name,
            contexts: Contexts::PLAYBACK,
            repeat,
            menu: None,
            palette: true,
            run,
            state: |_| CommandState::Enabled,
        }
    }

    pub const fn once(name: &'static str, run: fn(&mut CommandCx<'_>) -> Outcome) -> CommandDef {
        command(name, Repeat::Ignored, run)
    }

    pub const fn held(name: &'static str, run: fn(&mut CommandCx<'_>) -> Outcome) -> CommandDef {
        command(name, Repeat::Allowed, run)
    }

    pub fn order(cx: &mut CommandCx<'_>, order: Order) -> Outcome {
        cx.window.viewer.film.order(order)
    }

    /// Shows the new value for a moment. Not for the controller, which has it in its place.
    pub fn say(cx: &mut CommandCx<'_>, done: Outcome, what: Readout) -> Outcome {
        if done == Outcome::Done {
            cx.window.viewer.controls.read_out(what, cx.now);
            cx.window.dirty |= Dirty::CHROME;
        }
        done
    }

    /// The keys have words for the steps that the settings change.
    fn number(cx: &CommandCx<'_>) -> Option<f64> {
        let arg = cx.arg?.trim();
        let (sign, word) = match arg.strip_prefix('-') {
            Some(word) => (-1.0, word),
            None => (1.0, arg),
        };
        let number = match word {
            "short" => tune::SHORT_STEP.get(),
            "long" => tune::LONG_STEP.get(),
            "step" => tune::VOLUME_STEP.get(),
            _ => word.parse().ok()?,
        };
        number.is_finite().then_some(sign * number)
    }

    pub fn with(cx: &mut CommandCx<'_>, usual: f64, make: fn(f64) -> Order) -> Outcome {
        let number = number(cx).unwrap_or(usual);
        order(cx, make(number))
    }

    pub fn needs(cx: &mut CommandCx<'_>, make: fn(f64) -> Order) -> Outcome {
        match number(cx) {
            Some(number) => order(cx, make(number)),
            None => Outcome::Ignored,
        }
    }
}
