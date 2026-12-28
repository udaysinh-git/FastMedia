//! The picture of a film: saved frames, black bars, shape, turns and the decoder.

use fm_config::Settings;

use fm_core::{MediaKind, Orientation};
use fm_ui::t;
use fm_video::Command as Order;

use super::{once, order};
use crate::commands::media::clip;
use crate::commands::{CommandCx, CommandDef, Outcome};
use crate::redraw::Dirty;
use crate::viewer::film_picture::{self, ASPECTS, Adjusted, FILTERED, STORED};

/// Properties of mpv whose value `Playback::watched` has.
pub(super) const WATCHED: &[&str] = &[
    STORED[0],
    STORED[1],
    FILTERED[0],
    FILTERED[1],
    "deinterlace",
    "hwdec",
    "hwdec-current",
    "frame-drop-count",
];

/// The furthest that a colour goes, in steps to each side.
const STEPS: i32 = 9;

/// Properties of mpv that follow the settings.
pub(super) fn properties(settings: &Settings) -> Vec<(&'static str, String)> {
    let decoder = if settings.playback.hardware_decoding {
        "auto-copy"
    } else {
        "no"
    };
    let deinterlace = match settings.text("playback.deinterlace").as_str() {
        "auto" => "auto",
        "on" => "yes",
        _ => "no",
    };
    let megabytes = |key| format!("{}MiB", settings.number(key));
    vec![
        ("hwdec", decoder.into()),
        ("deinterlace", deinterlace.into()),
        ("demuxer-max-bytes", megabytes("video.network_cache_mb")),
        ("demuxer-max-back-bytes", megabytes("video.network_back_mb")),
    ]
}

pub(super) const COMMANDS: &[CommandDef] = &[
    // With `plain` without subtitles.
    once("playback.save_frame", clip::save_film_frame),
    once("playback.copy_frame", clip::copy_film_frame),
    // Without the bars, then over the whole window, then as the film is.
    once("playback.crop_bars", |cx| {
        if !is_film(cx) {
            return Outcome::Ignored;
        }
        film_picture::next_bars(cx.window, cx.now);
        Outcome::Done
    }),
    // The next one, or the one in the argument: `file`, `16:9`.
    once("playback.aspect", aspect),
    // Switches, or takes `off`, `auto` or `on`.
    once("playback.deinterlace", deinterlace),
    once("playback.hardware_decoding", hardware_decoding),
    once("playback.turn_right", |cx| turn(cx, Orientation::Rotate90)),
    once("playback.turn_left", |cx| turn(cx, Orientation::Rotate270)),
    once("playback.mirror", |cx| turn(cx, Orientation::FlipH)),
    // `brightness 1`, `contrast -1`, `saturation 1`, `gamma 1` or `usual`. Without an argument it
    // shows the usual colours for a comparison.
    once("playback.adjust", adjust),
];

fn is_film(cx: &CommandCx<'_>) -> bool {
    cx.window.viewer.film.kind() == Some(MediaKind::Video)
}

fn tell(cx: &mut CommandCx<'_>, text: String) -> Outcome {
    cx.window.viewer.controls.tell(text, cx.now);
    cx.window.dirty |= Dirty::CHROME | Dirty::MEDIA | Dirty::FLIGHT;
    Outcome::Done
}

fn turn(cx: &mut CommandCx<'_>, turn: Orientation) -> Outcome {
    let done = cx.window.viewer.film.turn(turn);
    cx.window.dirty |= Dirty::CHROME | Dirty::MEDIA | Dirty::FLIGHT;
    done
}

fn aspect(cx: &mut CommandCx<'_>) -> Outcome {
    if !is_film(cx) {
        return Outcome::Ignored;
    }
    let shape = cx.window.viewer.film.shape();
    let next = match (cx.arg, shape.aspect()) {
        (Some(word), _) => ASPECTS.iter().position(|(one, _)| *one == word.trim()),
        (None, None) => Some(0),
        (None, Some(index)) => Some(index + 1),
    };
    let next = next.filter(|index| *index < ASPECTS.len());
    shape.set_aspect(next);
    let name = next.map_or_else(|| t!("film-aspect-file"), |index| ASPECTS[index].0.into());
    tell(cx, t!("film-aspect-now", value = name))
}

fn now(cx: &CommandCx<'_>, name: &str) -> Option<String> {
    let now = cx.window.viewer.film.playback()?;
    now.watched.get(name).cloned()
}

fn deinterlace(cx: &mut CommandCx<'_>) -> Outcome {
    if !is_film(cx) {
        return Outcome::Ignored;
    }
    let is_off = now(cx, "deinterlace").is_none_or(|now| now == "no");
    let (value, name) = match cx.arg.map(str::trim) {
        Some("auto") => ("auto", t!("film-automatic")),
        Some("off") => ("no", t!("playback-off")),
        None if !is_off => ("no", t!("playback-off")),
        _ => ("yes", t!("film-on")),
    };
    order(cx, Order::set("deinterlace", value));
    tell(cx, t!("film-deinterlace-now", value = name))
}

fn hardware_decoding(cx: &mut CommandCx<'_>) -> Outcome {
    if !is_film(cx) {
        return Outcome::Ignored;
    }
    let is_off = now(cx, "hwdec").is_none_or(|now| now == "no");
    let (value, name) = if is_off {
        ("auto-copy", t!("film-on"))
    } else {
        ("no", t!("playback-off"))
    };
    order(cx, Order::set("hwdec", value));
    tell(cx, t!("film-hardware-now", value = name))
}

fn adjust(cx: &mut CommandCx<'_>) -> Outcome {
    if !is_film(cx) {
        return Outcome::Ignored;
    }
    let shape = cx.window.viewer.film.shape().clone();
    let mut to = shape.adjusted();
    let Some(arg) = cx.arg else {
        let text = if to == Adjusted::default() {
            t!("film-nothing-adjusted")
        } else if shape.compare() {
            t!("film-adjusted-colours")
        } else {
            t!("film-usual-colours")
        };
        return tell(cx, text);
    };
    let (part, by) = arg.trim().split_once(' ').unwrap_or((arg.trim(), "0"));
    if part == "usual" {
        shape.adjust(Adjusted::default());
        return tell(cx, t!("film-usual-colours"));
    }
    let (Some(value), Ok(by)) = (to.part(part), by.trim().parse::<i32>()) else {
        return Outcome::Ignored;
    };
    *value = value.saturating_add(by).clamp(-STEPS, STEPS);
    let shown = format!("{:+}", *value);
    shape.adjust(to);
    let text = match part {
        "brightness" => t!("film-brightness-now", value = shown),
        "contrast" => t!("film-contrast-now", value = shown),
        "saturation" => t!("film-colour-now", value = shown),
        _ => t!("film-shadows-now", value = shown),
    };
    tell(cx, text)
}
