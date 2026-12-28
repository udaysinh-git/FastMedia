//! What plays next, and when it stops.

use std::sync::Arc;

use fm_config::Repeat as Again;
use fm_ui::t;
use fm_ui::widgets::Notice;

use super::once;
use crate::browser;
use crate::commands::{
    Command, CommandCx, CommandDef, CommandState, Contexts, Outcome, Request, not_yet,
};
use crate::keep;
use crate::redraw::Dirty;
use crate::viewer::queue;

const ANYWHERE: Contexts = Contexts::PLAYBACK.union(Contexts::EVERYWHERE);

pub(super) const COMMANDS: &[CommandDef] = &[
    CommandDef {
        contexts: ANYWHERE,
        ..once("playback.next", |cx| turn(cx, true))
    },
    CommandDef {
        contexts: ANYWHERE,
        ..once("playback.previous", |cx| turn(cx, false))
    },
    once("playback.repeat", repeat),
    CommandDef {
        state: |cx| CommandState::Checked(cx.window.settings.playback.shuffle),
        ..once("playback.shuffle", shuffle)
    },
    not_yet("playback.lyrics", Contexts::PLAYBACK),
    CommandDef {
        contexts: Contexts::BROWSER,
        ..once("playback.enqueue", enqueue)
    },
    CommandDef {
        contexts: ANYWHERE,
        ..once("playback.close", |cx| queue::close(cx.window))
    },
    // The next four are for the list beside the cover, which counts from 0.
    once("playback.play_queued", |cx| match numbers(cx) {
        Some((index, _)) => queue::play(cx.window, cx.engine, index),
        None => Outcome::Ignored,
    }),
    once("playback.unqueue", |cx| match numbers(cx) {
        Some((index, _)) => queue::remove(cx.window, index),
        None => Outcome::Ignored,
    }),
    once("playback.move_queued", |cx| match numbers(cx) {
        Some((from, Some(to))) => queue::shift(cx.window, from, to),
        _ => Outcome::Ignored,
    }),
    once("playback.open_queued", |cx| {
        match queue::take_asked(cx.window) {
            Some(file) => {
                cx.requests.push(Request::OpenHere(vec![file]));
                Outcome::Done
            }
            None => Outcome::Ignored,
        }
    }),
];

fn numbers(cx: &CommandCx<'_>) -> Option<(usize, Option<usize>)> {
    let mut words = cx.arg?.split_whitespace().map(|word| word.parse().ok());
    Some((words.next()??, words.next().flatten()))
}

/// Without a song it goes to the next file, as the keys of a keyboard for music did before.
fn turn(cx: &mut CommandCx<'_>, forward: bool) -> Outcome {
    let done = queue::turn(cx.window, cx.engine, forward);
    if done == Outcome::Ignored {
        let way = if forward { "nav.next" } else { "nav.previous" };
        cx.commands.push(Command::new(way));
    }
    Outcome::Done
}

/// `off`, `one` or `folder`, or the one after the present one.
fn repeat(cx: &mut CommandCx<'_>) -> Outcome {
    let playback = &mut Arc::make_mut(&mut cx.window.settings).playback;
    let repeat = match (cx.arg, playback.repeat) {
        (Some("off"), _) | (None, Again::Folder) => Again::Off,
        (Some("one"), _) | (None, Again::Off) => Again::One,
        (Some("folder"), _) | (None, Again::One) => Again::Folder,
        _ => return Outcome::Ignored,
    };
    playback.repeat = repeat;
    configure(cx);
    keep::set(move |settings| settings.playback.repeat = repeat);
    let text = match repeat {
        Again::Off => t!("queue-repeat-off"),
        Again::One => t!("queue-repeat-one"),
        Again::Folder => t!("queue-repeat-folder"),
    };
    say(cx, text)
}

fn shuffle(cx: &mut CommandCx<'_>) -> Outcome {
    let playback = &mut Arc::make_mut(&mut cx.window.settings).playback;
    let on = match cx.arg {
        Some("on") => true,
        Some("off") => false,
        _ => !playback.shuffle,
    };
    playback.shuffle = on;
    configure(cx);
    queue::shuffle(cx.window);
    keep::set(move |settings| settings.playback.shuffle = on);
    let text = if on {
        t!("queue-shuffle-on")
    } else {
        t!("queue-shuffle-off")
    };
    say(cx, text)
}

fn configure(cx: &mut CommandCx<'_>) {
    let window = &mut *cx.window;
    window.viewer.film.configure(&window.settings);
}

fn say(cx: &mut CommandCx<'_>, text: String) -> Outcome {
    cx.window.viewer.controls.tell(text, cx.now);
    cx.window.dirty |= Dirty::CHROME;
    Outcome::Done
}

/// The chosen files, in the order of the folder.
fn enqueue(cx: &mut CommandCx<'_>) -> Outcome {
    use fm_core::GridSource as _;

    let Some(set) = browser::current(cx.window, cx.engine) else {
        return Outcome::Ignored;
    };
    let mut items: Vec<_> = cx.window.browser.grid.selection.items().collect();
    if items.is_empty() {
        items.extend(cx.window.focus);
    }
    items.sort_by_key(|item| set.index_of(*item));
    let count = queue::add(cx.window, cx.engine, &items);
    let text = if count == 0 {
        t!("queue-nothing")
    } else {
        t!("queue-added", count = count)
    };
    cx.window.viewer.say(Notice::new(text));
    cx.window.dirty |= Dirty::CHROME;
    Outcome::Done
}
