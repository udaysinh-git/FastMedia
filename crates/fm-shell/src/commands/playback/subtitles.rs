//! Subtitle tracks, their look and their time.

use fm_config::Settings;
use fm_video::Command as Order;

use super::{held, needs, once, order, say, with};
use crate::commands::{CommandDef, Contexts, not_yet};
use crate::viewer::controls::Readout;

/// Properties of mpv whose value `Playback::watched` has.
pub(super) const WATCHED: &[&str] = &[];

/// Properties of mpv that follow the settings.
pub(super) fn properties(_settings: &Settings) -> Vec<(&'static str, String)> {
    Vec::new()
}

pub(super) const COMMANDS: &[CommandDef] = &[
    once("playback.set_subtitle", |cx| {
        needs(cx, |id| {
            Order::SetSubtitle(Some(id as i64).filter(|id| *id > 0))
        })
    }),
    once("playback.subtitles", |cx| {
        let done = order(cx, Order::ToggleSubtitles);
        say(cx, done, Readout::Subtitles)
    }),
    once("playback.next_subtitle", |cx| {
        let done = order(cx, Order::NextSubtitle { back: false });
        say(cx, done, Readout::Subtitles)
    }),
    once("playback.previous_subtitle", |cx| {
        let done = order(cx, Order::NextSubtitle { back: true });
        say(cx, done, Readout::Subtitles)
    }),
    held("playback.subtitle_delay", |cx| {
        with(cx, 0.1, Order::AddSubtitleDelay)
    }),
    not_yet("playback.load_subtitle", Contexts::PLAYBACK),
    // The argument is a step, such as 0.1.
    not_yet("playback.subtitle_scale", Contexts::PLAYBACK),
    // The argument is a step in percent.
    not_yet("playback.subtitle_position", Contexts::PLAYBACK),
    // 1 for the next spoken line and -1 for the last one.
    not_yet("playback.subtitle_line", Contexts::PLAYBACK),
    // 1 and -1 move the subtitles so that the neighbouring line fits this moment.
    not_yet("playback.subtitle_shift", Contexts::PLAYBACK),
    not_yet("playback.second_subtitle", Contexts::PLAYBACK),
];
