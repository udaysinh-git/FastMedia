//! Subtitle tracks, their look and their time.

use std::sync::Arc;

use fm_config::{Settings, SubtitleSearch, SubtitleSettings, schema};
use fm_core::MediaKind;
use fm_video::Command as Order;

use super::{held, needs, once, order, say, with};
use crate::commands::{CommandCx, CommandDef, Outcome, Request};
use crate::redraw::Dirty;
use crate::settings::Change;
use crate::viewer::controls::Readout;
use crate::viewer::subtitle_room::{self, Tell};

/// Properties of mpv whose value `Playback::watched` has.
pub(super) const WATCHED: &[&str] = &[
    "sub-delay",
    "secondary-sid",
    // For the check marks of the menu.
    "sub-scale",
    "sub-font",
    "sub-color",
    "sub-back-color",
    "sub-ass-override",
];

/// Beside the film. mpv compares the names as the disk does.
const FOLDERS: &str = if cfg!(windows) {
    "Subs;Subtitles;Sub"
} else if cfg!(target_os = "macos") {
    "Subs:Subtitles:Sub"
} else {
    "Subs:subs:Subtitles:subtitles:Sub:sub"
};
pub(crate) const FONT: &str = "sans-serif";
pub(crate) const NO_BOX: &str = "#00000000";

/// Properties of mpv that follow the settings. The position is sent by `viewer/subtitle_room.rs`,
/// which keeps the text clear of the controller.
pub(super) fn properties(settings: &Settings) -> Vec<(&'static str, String)> {
    let look = &settings.subtitles;
    let or = |value: &str, usual: &str| if value.is_empty() { usual } else { value }.to_owned();
    let either = |is: bool, yes: &str, no: &str| if is { yes } else { no }.to_owned();
    // Files that only look like the name of the film are found in `subtitle_room/beside.rs`, since
    // mpv would choose them.
    let finds = look.search != SubtitleSearch::Off;
    vec![
        ("sub-scale", look.scale.to_string()),
        ("sub-font", or(&look.font, FONT)),
        ("sub-color", or(&look.color, "#ffffff")),
        ("sub-back-color", either(look.boxed, "#b0000000", NO_BOX)),
        // Older versions do not know it and draw a box for each colour.
        (
            "sub-border-style",
            either(look.boxed, "background-box", "outline-and-shadow"),
        ),
        (
            "sub-ass-override",
            either(look.override_styled, "force", "scale"),
        ),
        ("sub-auto", either(finds, "exact", "no")),
        ("sub-file-paths", FOLDERS.to_owned()),
    ]
}

pub(super) const COMMANDS: &[CommandDef] = &[
    // Tracks have numbers from 1. Zero is for no subtitles.
    once("playback.set_subtitle", |cx| match number(cx) {
        Some(id) => choose(cx, id as i64),
        None => Outcome::Ignored,
    }),
    once("playback.subtitles", toggle),
    once("playback.next_subtitle", |cx| next(cx, false)),
    once("playback.previous_subtitle", |cx| next(cx, true)),
    held("playback.subtitle_delay", |cx| {
        let done = with(cx, 0.1, Order::AddSubtitleDelay);
        tell(cx, done, Tell::Delay)
    }),
    // Shows the dialog of the system, or loads the file in its argument.
    once("playback.load_subtitle", load),
    // The argument is a step, such as 0.1.
    held("playback.subtitle_scale", |cx| {
        let step = number(cx).unwrap_or(0.1) as f32;
        change(cx, Tell::Size, |look| {
            look.scale = ((look.scale + step) * 100.0).round() / 100.0;
            look.scale = look.scale.clamp(0.1, 10.0);
        })
    }),
    // The argument is a step in percent.
    held("playback.subtitle_position", |cx| {
        let step = number(cx).unwrap_or(-1.0) as f32;
        change(cx, Tell::Position, |look| {
            look.position = (look.position + step).clamp(0.0, 100.0);
        })
    }),
    // For the menu: `scale 1.5`, `position 100`, `font Arial`, `color #ffff00`, `box` and `styled`.
    once("playback.subtitle_look", set_look),
    // 1 for the next spoken line and -1 for the last one.
    held("playback.subtitle_line", |cx| {
        let lines = number(cx).unwrap_or(1.0);
        let done = order(cx, Order::run(&["sub-seek", &format!("{lines:.0}")]));
        say(cx, done, Readout::Time)
    }),
    // 1 and -1 move the subtitles so that the neighbouring line fits this moment.
    held("playback.subtitle_shift", |cx| {
        let lines = number(cx).unwrap_or(1.0);
        let done = order(cx, Order::run(&["sub-step", &format!("{lines:.0}")]));
        tell(cx, done, Tell::Delay)
    }),
    // The next track for the upper edge, or the one with the number in its argument.
    once("playback.second_subtitle", second),
    once("playback.set_subtitle_delay", |cx| {
        let done = needs(cx, |delay| Order::set("sub-delay", delay));
        tell(cx, done, Tell::Delay)
    }),
];

fn number(cx: &CommandCx<'_>) -> Option<f64> {
    let number: f64 = cx.arg?.trim().parse().ok()?;
    number.is_finite().then_some(number)
}

fn tell(cx: &mut CommandCx<'_>, done: Outcome, what: Tell) -> Outcome {
    if done == Outcome::Done {
        cx.window.viewer.parts.subtitles.tell(what, cx.now);
        cx.window.dirty |= Dirty::CHROME;
    }
    done
}

fn choose(cx: &mut CommandCx<'_>, id: i64) -> Outcome {
    let id = Some(id).filter(|id| *id > 0);
    let now = cx.window.viewer.film.playback();
    // mpv shows a track once only.
    if id.is_some() && now.is_some_and(|now| subtitle_room::second(&now) == id) {
        order(cx, Order::set("secondary-sid", "no"));
    }
    let done = order(cx, Order::SetSubtitle(id));
    tell(cx, done, Tell::Track)
}

/// The number after `now` in `all`, with zero for none between the last and the first.
fn after(now: i64, all: impl Iterator<Item = i64>, back: bool) -> i64 {
    let all: Vec<i64> = [0].into_iter().chain(all).collect();
    let index = all.iter().position(|id| *id == now).unwrap_or(0);
    let step = if back { all.len() - 1 } else { 1 };
    all[(index + step) % all.len()]
}

fn next(cx: &mut CommandCx<'_>, back: bool) -> Outcome {
    let Some(now) = cx.window.viewer.film.playback() else {
        return Outcome::Ignored;
    };
    let second = subtitle_room::second(&now);
    let all = subtitle_room::tracks(&now).map(|track| track.id);
    let chosen = subtitle_room::chosen(&now).map_or(0, |track| track.id);
    let id = after(chosen, all.filter(|id| Some(*id) != second), back);
    choose(cx, id)
}

fn second(cx: &mut CommandCx<'_>) -> Outcome {
    let Some(now) = cx.window.viewer.film.playback() else {
        return Outcome::Ignored;
    };
    let id = match cx.arg {
        Some(_) => number(cx).unwrap_or(0.0) as i64,
        None => {
            let mut tracks = subtitle_room::tracks(&now);
            let first = tracks.find(|track| track.chosen).map(|track| track.id);
            let all = subtitle_room::tracks(&now).map(|track| track.id);
            let chosen = subtitle_room::second(&now).unwrap_or(0);
            after(chosen, all.filter(|id| Some(*id) != first), false)
        }
    };
    let track = if id > 0 { id.to_string() } else { "no".into() };
    order(cx, Order::set("secondary-sub-visibility", "yes"));
    let done = order(cx, Order::set("secondary-sid", track));
    tell(cx, done, Tell::Second)
}

/// Hides both subtitles or shows them. When none is chosen, the first track shows.
fn toggle(cx: &mut CommandCx<'_>) -> Outcome {
    let Some(now) = cx.window.viewer.film.playback() else {
        return Outcome::Ignored;
    };
    let mut tracks = subtitle_room::tracks(&now);
    let first = tracks.next().map(|track| track.id);
    let has_chosen = subtitle_room::tracks(&now).any(|track| track.chosen);
    if let Some(first) = first.filter(|_| !has_chosen) {
        return choose(cx, first);
    }
    let shown = if now.subtitles_shown { "no" } else { "yes" };
    order(cx, Order::set("secondary-sub-visibility", shown));
    let done = order(cx, Order::set("sub-visibility", shown));
    tell(cx, done, Tell::Track)
}

fn is_film(cx: &CommandCx<'_>) -> bool {
    cx.window.viewer.film.kind() == Some(MediaKind::Video)
}

fn load(cx: &mut CommandCx<'_>) -> Outcome {
    if !is_film(cx) {
        return Outcome::Ignored;
    }
    match cx.arg {
        Some(file) => {
            let file = std::path::absolute(file).unwrap_or_else(|_| file.into());
            cx.window.viewer.parts.subtitles.waiting.push(file);
            cx.window.dirty |= Dirty::CHROME;
        }
        None => {
            let folder = subtitle_room::folder(&cx.window.viewer);
            let dialog = &cx.window.places.subtitle;
            dialog.ask_for_subtitle(folder.as_deref());
        }
    }
    Outcome::Done
}

/// Changes the settings, and with them the film.
fn change(
    cx: &mut CommandCx<'_>,
    what: Tell,
    change: impl FnOnce(&mut SubtitleSettings),
) -> Outcome {
    if !is_film(cx) {
        return Outcome::Ignored;
    }
    let window = &mut *cx.window;
    let old = Arc::clone(&window.settings);
    change(&mut Arc::make_mut(&mut window.settings).subtitles);
    window.viewer.film.configure(&window.settings);
    // For the file and the other windows.
    let changes = schema::all().filter_map(|setting| {
        let value = window.settings.get(setting);
        (value != old.get(setting)).then_some(Change { setting, value })
    });
    cx.requests.push(Request::Change(changes.collect()));
    tell(cx, Outcome::Done, what)
}

fn set_look(cx: &mut CommandCx<'_>) -> Outcome {
    let Some(arg) = cx.arg.map(str::trim) else {
        return Outcome::Ignored;
    };
    let (part, value) = arg.split_once(' ').unwrap_or((arg, ""));
    let value = value.trim();
    let number = value.parse::<f32>().ok().filter(|one| one.is_finite());
    match (part, number) {
        ("scale", Some(scale)) => {
            change(cx, Tell::Size, |look| look.scale = scale.clamp(0.1, 10.0))
        }
        ("position", Some(position)) => change(cx, Tell::Position, |look| {
            look.position = position.clamp(0.0, 100.0);
        }),
        ("font", _) => change(cx, Tell::Track, |look| value.clone_into(&mut look.font)),
        ("color", _) => change(cx, Tell::Track, |look| value.clone_into(&mut look.color)),
        ("box", _) => change(cx, Tell::Track, |look| look.boxed = !look.boxed),
        ("styled", _) => change(cx, Tell::Track, |look| {
            look.override_styled = !look.override_styled;
        }),
        _ => Outcome::Ignored,
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::mpsc::{Receiver, channel};
    use std::time::{Duration, Instant};
    use std::{env, fs};

    use fm_gpu::GpuContext;
    use fm_video::{Options, Playback, Player, Stage, file_name};

    use super::*;

    const TIMEOUT: Duration = Duration::from_secs(30);
    const SIZE: [u32; 2] = [320, 180];

    struct Film {
        gpu: GpuContext,
        player: Player,
        woken: Receiver<()>,
    }

    impl Film {
        fn until(&self, what: &str, done: impl Fn(&Playback) -> bool) -> Playback {
            let start = Instant::now();
            loop {
                let now = self.player.playback();
                if done(&now) {
                    return now;
                }
                assert!(
                    start.elapsed() < TIMEOUT,
                    "waited too long: {what}, {now:?}"
                );
                let _ = self.woken.recv_timeout(Duration::from_millis(20));
            }
        }

        fn pixels(&self) -> Option<Vec<u8>> {
            let frame = self.player.frame().filter(|frame| frame.size == SIZE)?;
            let image = fm_gpu_test::read_back(&self.gpu, frame.view.texture());
            Some(image.bytes().to_vec())
        }

        /// How many pixels of the lower and of the upper half differ from `other`.
        fn different(&self, other: &[u8]) -> [usize; 2] {
            let Some(pixels) = self.pixels() else {
                return [0; 2];
            };
            let half = pixels.len() / 2;
            let count = |a: &[u8], b: &[u8]| {
                let pairs = a.chunks(4).zip(b.chunks(4));
                pairs.filter(|(a, b)| a[1].abs_diff(b[1]) > 60).count()
            };
            [
                count(&pixels[half..], &other[half..]),
                count(&pixels[..half], &other[..half]),
            ]
        }

        fn until_shown(&self, what: &str, plain: &[u8], is_right: impl Fn([usize; 2]) -> bool) {
            self.until(what, |_| is_right(self.different(plain)));
        }
    }

    #[test]
    fn a_file_beside_the_film_shows_and_so_does_one_that_is_loaded() {
        let Some(gpu) = fm_gpu_test::headless() else {
            return;
        };
        let folder = tempfile::tempdir().unwrap();
        let film = folder.path().join("clip.mp4");
        let clip = Path::new(env!("CARGO_MANIFEST_DIR")).join("../fm-video/tests/clip.mp4");
        fs::copy(clip, &film).unwrap();
        let line = |text: &str| format!("1\n00:00:00,000 --> 00:00:30,000\n{text}\n");
        fs::write(folder.path().join("clip.srt"), line("HHHHHHHHHH")).unwrap();
        let other = folder.path().join("other.srt");
        fs::write(&other, line("HHHHHHHHHH<br>HHHHHHHHHH")).unwrap();

        let (sender, woken) = channel();
        let mut mpv: Vec<(String, String)> = vec![("ao".into(), "null".into())];
        let set = properties(&Settings::default()).into_iter();
        mpv.extend(set.map(|(name, value)| (name.to_owned(), value)));
        let options = Options {
            mpv,
            watch: WATCHED.to_vec(),
        };
        let wake = Arc::new(move || {
            let _ = sender.send(());
        });
        let player = Player::new(options, wake).unwrap();
        player.set_output(&gpu, SIZE);
        player.load(&film);
        player.command(Order::Pause(true));
        let film = Film { gpu, player, woken };
        let now = film.until("the film opens", |now| {
            !matches!(now.stage, Stage::Idle | Stage::Opening)
        });
        if let Stage::Failed(reason) = &now.stage {
            let required = env::var("FM_VIDEO_TESTS").is_ok_and(|value| value == "required");
            assert!(!required, "{reason}");
            return;
        }
        film.player.command(Order::Pause(true));
        film.player.command(Order::SeekTo {
            to: 1.0,
            exact: true,
        });
        let title = |now: &Playback| subtitle_room::chosen(now)?.title.clone();
        film.until("the file beside the film", |now| {
            now.paused && title(now).as_deref() == Some("clip.srt")
        });
        film.until("a picture", |now| {
            now.position >= Duration::from_millis(900) && film.pixels().is_some()
        });

        // With and without the text, on the same picture.
        film.player.command(Order::set("sub-visibility", "no"));
        film.until("the end of the subtitles", |now| !now.subtitles_shown);
        std::thread::sleep(Duration::from_millis(500));
        let plain = film.pixels().unwrap();
        film.player.command(Order::set("sub-visibility", "yes"));
        film.until_shown("the text", &plain, |[below, above]| {
            below > 100 && above == 0
        });

        film.player.command(Order::set("sub-pos", 45));
        film.until_shown("a higher text", &plain, |[below, above]| {
            above > 100 && below == 0
        });
        film.player.command(Order::set("sub-pos", 100));

        let order = vec![b"sub-add".to_vec(), file_name(&other), b"cached".to_vec()];
        film.player.command(Order::Run(order));
        film.until("the loaded file", |now| {
            title(now).as_deref() == Some("other.srt") && subtitle_room::tracks(now).count() == 2
        });
        film.until_shown("its text", &plain, |[below, _]| below > 100);

        // The first one again, at the upper edge.
        film.player.command(Order::set("secondary-sid", 1));
        film.until("second subtitles", |now| {
            subtitle_room::second(now) == Some(1) && title(now).as_deref() == Some("other.srt")
        });
        film.until_shown("both", &plain, |both| both.iter().all(|count| *count > 100));

        film.player.command(Order::set("secondary-sid", "no"));
        film.player.command(Order::SetSubtitle(None));
        film.until("no subtitles", |now| subtitle_room::chosen(now).is_none());
        film.until_shown("the plain picture", &plain, |both| both == [0; 2]);
    }

    #[test]
    fn tracks_come_in_turn() {
        let all = || [1, 3].into_iter();
        assert_eq!(after(0, all(), false), 1);
        assert_eq!(after(1, all(), false), 3);
        assert_eq!(after(3, all(), false), 0);
        assert_eq!(after(0, all(), true), 3);
        assert_eq!(after(0, [].into_iter(), true), 0);
    }
}
