//! Chapters, bookmarks and other moments of a film.

use fm_video::Command as Order;

use super::{once, order, say};
use crate::commands::{CommandDef, Contexts, Outcome, not_yet};
use crate::viewer::controls::Readout;

/// Properties of mpv whose value `Playback::watched` has.
pub(super) const WATCHED: &[&str] = &[BUFFERED];
/// How much of the pause for loading is over, in percent.
pub(crate) const BUFFERED: &str = "cache-buffering-state";

pub(super) const COMMANDS: &[CommandDef] = &[
    once("playback.next_chapter", |cx| {
        let done = order(cx, Order::Chapter(1));
        say(cx, done, Readout::Time)
    }),
    once("playback.previous_chapter", |cx| {
        let done = order(cx, Order::Chapter(-1));
        say(cx, done, Readout::Time)
    }),
    // The bar with the timeline, and the time as text.
    once("playback.show_progress", |cx| {
        if cx.window.viewer.film.kind().is_none() {
            return Outcome::Ignored;
        }
        cx.window.viewer.controls.call(cx.now);
        say(cx, Outcome::Done, Readout::Time)
    }),
    not_yet("playback.bookmark", Contexts::PLAYBACK),
    not_yet("playback.next_bookmark", Contexts::PLAYBACK),
    not_yet("playback.previous_bookmark", Contexts::PLAYBACK),
    not_yet("playback.skip_intro", Contexts::PLAYBACK),
    not_yet("playback.seek_back", Contexts::PLAYBACK),
    not_yet("playback.statistics", Contexts::PLAYBACK),
    not_yet("playback.save_clip", Contexts::PLAYBACK),
];
