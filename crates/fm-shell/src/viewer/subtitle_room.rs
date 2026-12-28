//! What the window does for subtitles: it gives the player the files that were dropped, chosen or
//! found beside the film, keeps the text clear of the controller and of the edges of the window,
//! and says what a key has changed.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use fm_config::{Settings, SubtitleSearch};
use fm_core::{MediaKind, Orientation};
use fm_ui::t;
use fm_video::{Command as Order, Playback, Stage, Track, TrackKind, file_name};

use super::film_menus::track_name;
use super::{SyncCx, ViewerState, Wake};
use crate::args::remote_url;
use crate::keep;
use crate::redraw::Dirty;
use crate::startup::spawn;
use crate::state::WindowState;

mod beside;

use beside::Beside;

/// As long as the text at the upper left stays. The player may answer an order a little later.
const TELL_FOR: Duration = Duration::from_secs(2);
/// Second subtitles hang down from their place, in percent of the picture.
const LINES: f64 = 12.0;
/// A held key changes the look many times.
const SAVE_AFTER: Duration = Duration::from_millis(500);

#[derive(Default)]
pub(crate) struct State {
    /// The film that the rest belongs to.
    file: Option<PathBuf>,
    /// Files for the player as soon as it has the film.
    pub waiting: Vec<PathBuf>,
    /// A worker looks for them.
    found: Arc<Mutex<Option<Beside>>>,
    /// `sub-pos` and `secondary-sub-pos`, as they were sent last.
    places: Option<[f64; 2]>,
    telling: Option<Telling>,
    /// The look has changed and is not in the settings file yet.
    unsaved: Option<Instant>,
}

/// What a command has changed.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Tell {
    Track,
    Second,
    Delay,
    Size,
    Position,
    /// The order to the player, by which it says that it did not take the file.
    Loaded {
        order: String,
        name: String,
    },
}

struct Telling {
    what: Tell,
    since: Instant,
    text: String,
}

impl State {
    /// Shows the value for a moment. Set `Dirty::CHROME` too.
    pub fn tell(&mut self, what: Tell, now: Instant) {
        self.telling = Some(Telling {
            what,
            since: now,
            text: String::new(),
        });
    }

    /// The settings of the window have another look, which the next start should have too.
    pub fn changed(&mut self, now: Instant) {
        self.unsaved = Some(now);
    }

    fn open(&mut self, file: &Path, settings: &Settings, wake: Option<fm_engine::Wake>) {
        *self = Self {
            file: Some(file.to_owned()),
            unsaved: self.unsaved,
            ..Self::default()
        };
        let search = settings.subtitles.search;
        if search == SubtitleSearch::Off || remote_url(file).is_some() {
            return;
        }
        let (file, found) = (file.to_owned(), Arc::clone(&self.found));
        let look = move || {
            let beside = beside::find(&file, search);
            *found.lock().unwrap_or_else(PoisonError::into_inner) = Some(beside);
            if let Some(wake) = wake {
                wake();
            }
        };
        if let Err(error) = spawn("subtitles", look) {
            tracing::warn!(%error, "cannot look for subtitles");
        }
    }

    /// The orders for the files that have come.
    fn load(&mut self, now: Instant) -> Vec<Order> {
        let mut orders = Vec::new();
        let mut files = std::mem::take(&mut self.waiting);
        beside::drop_pictures(&mut files);
        for (index, file) in files.iter().enumerate() {
            // The first one is chosen, and one that is known already is not loaded again.
            let how: &[u8] = if index == 0 { b"cached" } else { b"auto" };
            let line = vec![b"sub-add".to_vec(), file_name(file), how.to_vec()];
            if index == 0 {
                let name = file.file_name().unwrap_or_default();
                let what = Tell::Loaded {
                    order: String::from_utf8_lossy(&line.join(&b' ')).into_owned(),
                    name: name.to_string_lossy().into_owned(),
                };
                self.tell(what, now);
                orders.push(Order::set("sub-visibility", "yes"));
            }
            orders.push(Order::Run(line));
        }
        let mut found = self.found.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(found) = found.take() {
            let add = |command: &[u8], file: &PathBuf| {
                Order::Run(vec![command.to_vec(), file_name(file), b"auto".to_vec()])
            };
            orders.extend(found.subtitles.iter().map(|file| add(b"sub-add", file)));
            orders.extend(found.sounds.iter().map(|file| add(b"audio-add", file)));
        }
        orders
    }
}

/// The subtitles that show.
pub(crate) fn chosen(now: &Playback) -> Option<&Track> {
    let mut tracks = tracks(now).filter(|_| now.subtitles_shown);
    tracks.find(|track| track.chosen)
}

/// The number of the second subtitles.
pub(crate) fn second(now: &Playback) -> Option<i64> {
    let id = now.watched.get("secondary-sid")?.parse().ok();
    id.filter(|id| *id > 0)
}

pub(crate) fn tracks(now: &Playback) -> impl Iterator<Item = &Track> {
    let tracks = now.about.tracks.iter();
    tracks.filter(|track| track.kind == TrackKind::Subtitle)
}

#[cfg(feature = "automation")]
pub(crate) fn name(track: &Track) -> String {
    track_name(track)
}

/// Where a dialog for a subtitle file starts.
pub(crate) fn folder(viewer: &ViewerState) -> Option<PathBuf> {
    let file = viewer.film.file()?;
    let folder = file.parent().filter(|_| remote_url(file).is_none());
    folder.map(Path::to_owned)
}

/// Seconds without zeros at the end.
fn seconds(value: &str) -> String {
    let value: f64 = value.parse().unwrap_or(0.0);
    let text = format!("{value:+.2}");
    if value.abs() < 0.005 {
        return "0".to_owned();
    }
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

fn text(what: &Tell, now: &Playback, settings: &Settings) -> String {
    let look = &settings.subtitles;
    let name = |track: Option<&Track>| track.map_or_else(|| t!("playback-off"), track_name);
    match what {
        Tell::Track => t!("playback-subtitles-now", track = name(chosen(now))),
        Tell::Second => {
            let second = second(now).and_then(|id| tracks(now).find(|track| track.id == id));
            t!("subtitles-second-now", track = name(second))
        }
        Tell::Delay => {
            let delay = now.watched.get("sub-delay").map_or("0", String::as_str);
            t!("subtitles-delay-now", seconds = seconds(delay))
        }
        Tell::Size => {
            let value = format!("{:.0}", look.scale * 100.0);
            t!("subtitles-size-now", value = value)
        }
        Tell::Position => {
            let value = format!("{:.0}", look.position);
            t!("subtitles-position-now", value = value)
        }
        Tell::Loaded { order, name } if now.refused.contains(order) => {
            t!("subtitles-refused", name = name.as_str())
        }
        Tell::Loaded { name, .. } => t!("playback-subtitles-now", track = name.as_str()),
    }
}

/// The part of the picture that nothing covers, from the upper to the lower end in percent.
fn visible(viewer: &ViewerState, now: &Playback, cx: &SyncCx<'_>) -> Option<[f64; 2]> {
    // mpv draws the text into the picture before it is turned.
    now.size
        .filter(|_| now.orientation == Orientation::Normal)?;
    let stage = viewer.stage.borrow();
    let view = stage.camera.view();
    let height = f64::from(stage.camera.picture().height) * view.zoom;
    if height < 1.0 {
        return None;
    }
    let covered = if viewer.controls.is_shown() {
        viewer.controls.height() * cx.scale
    } else {
        0.0
    };
    let start = f64::from(cx.viewport.y);
    let end = f64::from(cx.viewport.y + cx.viewport.height - covered);
    let top = view.centre.y - height / 2.0;
    Some([start, end].map(|at| (at - top) / height * 100.0))
}

/// The places of both subtitles. In steps, since each change draws the picture again.
fn places(wanted: f64, visible: Option<[f64; 2]>) -> [f64; 2] {
    let [start, end] = visible.unwrap_or([0.0, 100.0]);
    let step = |place: f64| (place * 2.0).floor() / 2.0;
    let first = if end < 100.0 {
        wanted.min(step(end).max(0.0))
    } else {
        wanted
    };
    let second = if start > 0.0 {
        (step(start) + LINES).min(100.0)
    } else {
        0.0
    };
    [first, second]
}

/// Other windows read the file when they get the focus.
fn save(settings: &Settings) {
    let look = settings.subtitles.clone();
    keep::set(move |settings| {
        let kept = &mut settings.subtitles;
        kept.scale = look.scale;
        kept.position = look.position;
        kept.font = look.font;
        kept.color = look.color;
        kept.boxed = look.boxed;
        kept.override_styled = look.override_styled;
    });
}

/// Once per frame, after the controller has got its place: `controls.height()` and the camera of
/// the stage say what is covered.
pub(super) fn follow(window: &mut WindowState, cx: &SyncCx<'_>, wake: &mut Wake) {
    let viewer = &mut window.viewer;
    let unsaved = &mut viewer.parts.subtitles.unsaved;
    if unsaved.is_some_and(|since| wake.over(since, SAVE_AFTER, cx.now)) {
        *unsaved = None;
        save(&window.settings);
    }
    let is_film = viewer.film.kind() == Some(MediaKind::Video);
    let (Some(file), Some(now)) = (
        viewer.film.file().filter(|_| is_film),
        viewer.film.playback(),
    ) else {
        viewer.parts.subtitles = State {
            unsaved: viewer.parts.subtitles.unsaved,
            ..State::default()
        };
        return;
    };
    let visible = visible(viewer, &now, cx);
    let state = &mut viewer.parts.subtitles;
    if state.file.as_deref() != Some(file) {
        state.open(file, &window.settings, viewer.wake.clone());
    }
    state.waiting.extend(window.places.subtitle.take());
    state.waiting.extend(window.places.take_subtitles());
    match now.stage {
        Stage::Ready => {
            for order in state.load(cx.now) {
                viewer.film.order(order);
            }
        }
        Stage::Failed(_) => state.waiting.clear(),
        Stage::Idle | Stage::Opening => {}
    }

    let places = places(window.settings.subtitles.position.into(), visible);
    if state.places != Some(places) {
        state.places = Some(places);
        let [first, second] = places;
        viewer.film.order(Order::set("sub-pos", first));
        // Older versions of mpv do not know it.
        viewer.film.order(Order::set("secondary-sub-pos", second));
    }

    if let Some(telling) = &mut state.telling {
        if wake.over(telling.since, TELL_FOR, cx.now) {
            state.telling = None;
            return;
        }
        let text = text(&telling.what, &now, &window.settings);
        if text != telling.text {
            telling.text.clone_from(&text);
            viewer.controls.tell(text, telling.since);
            window.dirty |= Dirty::CHROME;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subtitles_stay_in_the_visible_part() {
        assert_eq!(places(100.0, None), [100.0, 0.0]);
        assert_eq!(places(100.0, Some([-5.0, 104.0])), [100.0, 0.0]);
        // The controller covers the lower part, and the user wants them higher or not.
        assert_eq!(places(100.0, Some([0.0, 84.7])), [84.5, 0.0]);
        assert_eq!(places(60.0, Some([0.0, 84.7])), [60.0, 0.0]);
        // A film that fills the window is cut at both ends.
        assert_eq!(places(100.0, Some([10.0, 90.0])), [90.0, 22.0]);
    }

    #[test]
    fn a_delay_is_short() {
        assert_eq!(seconds("0.100000"), "+0.1");
        assert_eq!(seconds("-1.250000"), "-1.25");
        assert_eq!(seconds("10.000000"), "+10");
        assert_eq!(seconds("0.000000"), "0");
        assert_eq!(seconds("-0.000000"), "0");
    }
}
