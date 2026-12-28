//! Play, seek, frames, speed and loops.

use fm_core::tune;
use fm_video::Command as Order;

use super::{held, needs, once, order, say, with};
use crate::commands::{CommandDef, CommandState};
use crate::viewer::controls::Readout;

pub(super) const COMMANDS: &[CommandDef] = &[
    CommandDef {
        state: |cx| CommandState::Checked(cx.window.viewer.film.is_playing()),
        ..once("playback.toggle", |cx| {
            cx.window.viewer.film.play_or_pause()
        })
    },
    once("playback.play", |cx| order(cx, Order::Pause(false))),
    once("playback.pause", |cx| order(cx, Order::Pause(true))),
    held("playback.seek", |cx| {
        let usual = tune::SHORT_STEP.get();
        let done = with(cx, usual, |by| Order::Seek { by, exact: false });
        say(cx, done, Readout::Time)
    }),
    held("playback.seek_exact", |cx| {
        let done = with(cx, 1.0, |by| Order::Seek { by, exact: true });
        say(cx, done, Readout::Time)
    }),
    // The next two are for a timeline: while it is dragged, and for a click or its release.
    once("playback.scrub_to", |cx| {
        needs(cx, |to| Order::SeekTo { to, exact: false })
    }),
    once("playback.seek_to", |cx| {
        needs(cx, |to| Order::SeekTo { to, exact: true })
    }),
    once("playback.start", |cx| {
        let start = Order::SeekTo {
            to: 0.0,
            exact: true,
        };
        let done = order(cx, start);
        say(cx, done, Readout::Time)
    }),
    held("playback.next_frame", |cx| {
        order(cx, Order::Frame { back: false })
    }),
    held("playback.previous_frame", |cx| {
        order(cx, Order::Frame { back: true })
    }),
    held("playback.slower", |cx| {
        let done = order(cx, Order::MultiplySpeed(1.0 / 1.1));
        say(cx, done, Readout::Speed)
    }),
    held("playback.faster", |cx| {
        let done = order(cx, Order::MultiplySpeed(1.1));
        say(cx, done, Readout::Speed)
    }),
    once("playback.half_speed", |cx| {
        let done = order(cx, Order::MultiplySpeed(0.5));
        say(cx, done, Readout::Speed)
    }),
    once("playback.double_speed", |cx| {
        let done = order(cx, Order::MultiplySpeed(2.0));
        say(cx, done, Readout::Speed)
    }),
    once("playback.normal_speed", |cx| {
        let done = order(cx, Order::SetSpeed(1.0));
        say(cx, done, Readout::Speed)
    }),
    once("playback.set_speed", |cx| needs(cx, Order::SetSpeed)),
    once("playback.loop_file", |cx| order(cx, Order::ToggleLoop)),
    once("playback.loop_point", |cx| order(cx, Order::LoopPoint)),
];
