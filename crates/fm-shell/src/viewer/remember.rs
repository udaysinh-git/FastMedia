//! What the viewer keeps over restarts: how it looks, how loud it is, where films were left and
//! which tracks were chosen. `keep` has it in memory for all windows and writes it.

use fm_config::{Settings, ViewerLook};
use fm_ui::theme::Canvas;

use super::{Behind, Status, SyncCx, ViewerState};
use crate::keep;
use crate::state::WindowState;

#[cfg(feature = "video")]
pub(super) use films::Places;

const CANVASES: &[(Canvas, &str)] = &[
    (Canvas::Theme, "theme"),
    (Canvas::Black, "black"),
    (Canvas::Dark, "dark"),
    (Canvas::MidGrey, "mid_grey"),
    (Canvas::Light, "light"),
    (Canvas::White, "white"),
];
const BEHIND: &[(Behind, &str)] = &[
    (Behind::Checkerboard, "checkerboard"),
    (Behind::Black, "black"),
    (Behind::White, "white"),
    (Behind::Canvas, "canvas"),
];
const STATUS: &[(Status, &str)] = &[
    (Status::Off, "off"),
    (Status::Name, "name"),
    (Status::Full, "full"),
];
/// In the order of `Edges::pins`.
const PINS: [[&str; 2]; 3] = [
    ["filmstrip", "filmstrip full_screen"],
    ["tools", "tools full_screen"],
    ["info", "info full_screen"],
];

fn word<T: PartialEq>(words: &[(T, &'static str)], value: &T) -> &'static str {
    let found = words.iter().find(|(one, _)| one == value);
    found.map_or("", |(_, word)| word)
}

fn value<T: Copy + Default>(words: &[(T, &'static str)], word: &str) -> T {
    let found = words.iter().find(|(_, one)| *one == word);
    found.map_or_else(T::default, |(value, _)| *value)
}

/// What the user has chosen by key.
#[derive(Clone, Copy, PartialEq)]
struct Chosen {
    canvas: Canvas,
    behind: Behind,
    status: Status,
    strip: bool,
    zoom_lock: bool,
    pins: [[bool; 2]; 3],
}

impl Chosen {
    fn of(viewer: &ViewerState) -> Self {
        let options = &viewer.options;
        Self {
            canvas: options.canvas,
            behind: options.behind,
            status: options.status,
            strip: options.strip,
            zoom_lock: viewer.stage.borrow().camera.lock,
            pins: viewer.panels.edges.pins(),
        }
    }

    fn read(kept: &ViewerLook) -> Self {
        let is_pinned = |name: &str| kept.pins.iter().any(|pin| pin == name);
        Self {
            canvas: value(CANVASES, &kept.canvas),
            behind: value(BEHIND, &kept.behind),
            status: value(STATUS, &kept.status),
            strip: kept.strip,
            zoom_lock: kept.zoom_lock,
            pins: PINS.map(|names| names.map(is_pinned)),
        }
    }

    fn apply(self, viewer: &mut ViewerState) {
        let options = &mut viewer.options;
        options.behind = self.behind;
        options.status = self.status;
        options.strip = self.strip;
        viewer.stage.borrow_mut().camera.lock = self.zoom_lock;
        viewer.panels.edges.set_pins(self.pins);
    }

    fn kept(self, usual: Canvas) -> ViewerLook {
        let names = PINS.iter().flatten().zip(self.pins.iter().flatten());
        let names = names.filter(|(_, is_pinned)| **is_pinned);
        ViewerLook {
            canvas: word(CANVASES, &self.canvas).into(),
            usual_canvas: word(CANVASES, &usual).into(),
            behind: word(BEHIND, &self.behind).into(),
            status: word(STATUS, &self.status).into(),
            strip: self.strip,
            zoom_lock: self.zoom_lock,
            pins: names.map(|(name, _)| (*name).to_owned()).collect(),
            usual: String::new(),
        }
    }
}

/// Of one window.
#[derive(Default)]
pub(crate) struct State {
    /// What was noted last, and the canvas of the settings. `None` until the state is read.
    noted: Option<(Chosen, Canvas)>,
    /// What the settings said about the rest of the look.
    usual: Usual,
}

/// The settings that a key changes for a window: transparency, status, strip and zoom lock.
type Usual = [String; 4];

fn usual_words(settings: &Settings) -> Usual {
    [
        settings.text("image.transparency"),
        settings.text("viewer.status"),
        settings.is_on("viewer.strip").to_string(),
        settings.is_on("viewer.keep_zoom").to_string(),
    ]
}

/// `None` for "window", the colour that the window has.
pub(super) fn canvas_named(name: &str) -> Option<Canvas> {
    let found = CANVASES.iter().find(|(_, one)| *one == name);
    found.map(|(canvas, _)| *canvas)
}

/// The settings were read, for the first time or again, and the canvas is that of the settings.
pub(super) fn configured(viewer: &mut ViewerState, settings: &Settings) {
    if !keep::is_loaded() {
        return;
    }
    let usual = viewer.options.canvas;
    let words = usual_words(settings);
    let before = match viewer.parts.remember.noted {
        Some(_) => Some(std::mem::take(&mut viewer.parts.remember.usual)),
        // A file of an earlier version does not have them, and there were only the usual ones.
        None => keep::read(|state| {
            let kept = &state.look.as_ref()?.usual;
            let mut kept = kept.split_whitespace().map(str::to_owned);
            let all = [kept.next(), kept.next(), kept.next(), kept.next()];
            let usual = usual_words(&Settings::default());
            Some(match all {
                [Some(a), Some(b), Some(c), Some(d)] => [a, b, c, d],
                _ => usual,
            })
        }),
    };
    let known = match viewer.parts.remember.noted {
        Some(noted) => Some(noted),
        None => keep::read(|state| {
            let kept = state.look.as_ref()?;
            Some((Chosen::read(kept), value(CANVASES, &kept.usual_canvas)))
        }),
    };
    if let Some((chosen, before)) = known {
        if viewer.parts.remember.noted.is_none() {
            let mut chosen = chosen;
            if !settings.is_on("viewer.remember_pins") {
                chosen.pins = viewer.panels.edges.pins();
            }
            chosen.apply(viewer);
        }
        // Another colour in the settings is the newer choice.
        if before == usual {
            viewer.options.canvas = chosen.canvas;
        }
    }
    let is_new = |at: usize| before.as_ref().is_none_or(|before| before[at] != words[at]);
    if is_new(0) {
        viewer.options.behind = value(BEHIND, &words[0]);
    }
    if is_new(1) {
        viewer.options.status = value(STATUS, &words[1]);
    }
    if is_new(2) {
        viewer.options.strip = words[2] == "true";
    }
    if is_new(3) {
        viewer.stage.borrow_mut().camera.lock = words[3] == "true";
    }
    // The first look at the settings changes nothing that has to be written.
    let changed = viewer.parts.remember.noted.is_some() && (0..4).any(is_new);
    let noted = Chosen::of(viewer);
    viewer.parts.remember.noted = Some((noted, usual));
    viewer.parts.remember.usual = words;
    if changed {
        keep_look(viewer, noted, usual);
    }
}

fn keep_look(viewer: &ViewerState, chosen: Chosen, usual: Canvas) {
    let mut look = chosen.kept(usual);
    look.usual = viewer.parts.remember.usual.join(" ");
    keep::change(|state| state.look = Some(look));
}

fn note_look(viewer: &mut ViewerState) {
    let now = Chosen::of(viewer);
    if let Some((noted, usual)) = viewer.parts.remember.noted
        && noted != now
    {
        viewer.parts.remember.noted = Some((now, usual));
        keep_look(viewer, now, usual);
    }
}

/// Once per frame, in every mode.
pub(super) fn follow(window: &mut WindowState, cx: &SyncCx<'_>) {
    note_look(&mut window.viewer);
    #[cfg(feature = "video")]
    films::follow(window, cx);
    #[cfg(not(feature = "video"))]
    let _ = cx;
}

/// Before a window closes, also at the end of the program.
pub(crate) fn closing(viewer: &mut ViewerState) {
    note_look(viewer);
    #[cfg(feature = "video")]
    viewer.film.remember();
}

/// The word for the canvas on screen, for scripts.
#[cfg(feature = "automation")]
pub(crate) fn canvas(viewer: &ViewerState) -> &'static str {
    word(CANVASES, &viewer.options.canvas)
}

/// The file has only this in place of a path or an address.
#[cfg(any(feature = "video", feature = "model3d"))]
fn digest(name: &[u8]) -> String {
    use std::fmt::Write as _;

    use fm_core::{Location, PlaceId, SourceKey, VPath, Version};

    let location = Location {
        place: PlaceId::LOCAL,
        path: VPath::remote(name),
        member: None,
    };
    let key = SourceKey::new(b"progress", &location, &Version::default());
    key.0.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

/// The key of the folder of a file.
#[cfg(feature = "model3d")]
pub(super) fn folder_key(file: &std::path::Path) -> Option<String> {
    Some(digest(file.parent()?.as_os_str().as_encoded_bytes()))
}

#[cfg(feature = "video")]
mod films {
    use std::path::Path;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use fm_config::{
        FilePlace, FolderTracks, RememberSpeed, Settings, Sound, TrackChoice, WhenPaging,
    };
    use fm_core::{GridSource as _, ItemId, MediaKind, Orientation, SetId, tune};
    use fm_engine::Engine;
    use fm_ui::widgets::Notice;
    use fm_ui::{t, text};
    use fm_video::{Command as Order, Playback, Player, Stage, TrackKind};

    use super::super::SyncCx;
    use super::digest;
    use crate::commands::{Command, playback};
    use crate::keep;
    use crate::redraw::Dirty;
    use crate::state::{Mode, WindowState};

    const NEARLY_OVER: f64 = 0.95;
    /// A shorter sound is a song, which starts at the beginning.
    const LONG_SOUND: Duration = Duration::from_secs(600);
    /// While a film plays, so that little is lost when the program does not end by itself.
    const NOTE_EVERY: Duration = Duration::from_secs(30);
    /// After this time, other tracks than the ones asked for are the choice of the user.
    const TRACKS_COME: Duration = Duration::from_secs(2);

    /// The chosen tracks by number: sound, and subtitles that show.
    type Tracks = (Option<i64>, Option<i64>);

    /// What is kept about the films and songs of one window.
    #[derive(Default)]
    pub(in crate::viewer) struct Places {
        open: Option<Open>,
        /// The set that the viewer showed in the last frame.
        viewing: Option<SetId>,
        /// The file came by going through a folder.
        paging: bool,
        /// The next file comes by itself, at the end of the one before.
        going_on: bool,
        /// The file was opened before the state was read.
        early: bool,
        /// It has to be opened again, now that the state is there.
        again: bool,
        /// The player has got the volume of the last time.
        has_volume: bool,
        hush: Hush,
        noted: Option<Instant>,
        /// Where the file goes on, when that came out only after it was opened.
        resumed: Option<Duration>,
        /// The chosen device was not there the last time.
        missing: Option<String>,
    }

    /// Muted because the film came by going through a folder.
    #[derive(Clone, Copy, Default, Eq, PartialEq)]
    enum Hush {
        #[default]
        No,
        Asked,
        Yes,
    }

    /// The file that plays.
    struct Open {
        item: ItemId,
        kind: MediaKind,
        /// `None` when nothing may be kept about it.
        keys: Option<Keys>,
        /// Size and date, as soon as the folder is listed so far.
        version: Option<(u64, Option<i64>)>,
        kept: Option<FilePlace>,
        start: Option<Duration>,
        resumes: bool,
        speed: RememberSpeed,
        /// What the user has added to the turn of the file.
        turn: Orientation,
        /// The player has told a position.
        has_begun: bool,
        tracks: Known,
        /// The user knows that the device is gone.
        told: bool,
    }

    struct Keys {
        file: String,
        folder: String,
    }

    enum Known {
        New,
        Asked(Tracks, Instant),
        Is(Tracks),
    }

    fn version(engine: &Engine, item: ItemId) -> Option<(u64, Option<i64>)> {
        let set = engine.snapshot(item.set)?;
        let row = set.row(item)?;
        Some((row.size?, row.mtime_ns))
    }

    /// What is kept about the file under the name that it had before.
    fn kept_elsewhere((size, date): (u64, Option<i64>)) -> Option<FilePlace> {
        keep::read(|state| state.progress.moved(size, date).cloned())
    }

    /// Whether the settings allow to keep something about the file.
    fn may_remember(engine: &Engine, settings: &Settings, item: ItemId) -> bool {
        let set = engine.snapshot(item.set);
        let Some(location) = set.and_then(|set| set.store.location(item.slot)) else {
            return false;
        };
        let is_local = location.path.as_local().is_some();
        settings.history.0 && (is_local || engine.servers().may_keep(&location))
    }

    impl Places {
        /// Whether the file that plays has to be opened again.
        pub fn again(&self) -> bool {
            self.again
        }

        /// Opens the file again and goes on where it was left.
        pub fn try_again(&mut self) {
            self.again = true;
        }

        /// The user has turned the subtitles off for the films of this folder.
        pub fn wants_no_subtitles(&self) -> bool {
            let keys = self.open.as_ref().and_then(|open| open.keys.as_ref());
            keys.is_some_and(|keys| {
                keep::read(|state| {
                    let kept = state.progress.folder(&keys.folder)?;
                    Some(kept.subtitles.as_ref()?.number == 0)
                })
                .unwrap_or(false)
            })
        }

        /// The next file is not one that the user pages to.
        pub fn goes_on(&mut self) {
            self.going_on = true;
        }

        pub fn is_going_on(&self) -> bool {
            self.going_on
        }

        /// The settings were read. Files that were opened before that did not know their place.
        pub fn configured(&mut self) {
            if self.early && keep::is_loaded() {
                self.early = false;
                self.again = true;
                self.open = None;
            }
        }

        /// Before a file is opened. A file of a server has its address in place of the path.
        /// Returns where it goes on.
        pub fn start(
            &mut self,
            engine: &Engine,
            settings: &Settings,
            (item, kind, file): (ItemId, MediaKind, &Path),
        ) -> Option<Duration> {
            let again = std::mem::take(&mut self.again);
            self.early = !keep::is_loaded();
            let going_on = std::mem::take(&mut self.going_on);
            self.paging = !again && !going_on && self.viewing == Some(item.set);
            self.noted = None;
            let keys = may_remember(engine, settings, item).then(|| {
                let folder = file.parent().unwrap_or(file);
                Keys {
                    file: digest(file.as_os_str().as_encoded_bytes()),
                    folder: digest(folder.as_os_str().as_encoded_bytes()),
                }
            });
            let version = version(engine, item);
            let kept = keys
                .as_ref()
                .and_then(|keys| keep::read(|state| state.progress.file(&keys.file).cloned()));
            let kept = kept.filter(|kept| {
                kept.is_of(
                    version.map(|(size, _)| size),
                    version.and_then(|(_, date)| date),
                )
            });
            let kept = kept.or_else(|| {
                keys.as_ref()?;
                kept_elsewhere(version?)
            });
            let resumes = settings.playback.resume;
            let seconds = kept.as_ref().and_then(|kept| kept.seconds);
            let start = seconds.filter(|_| resumes);
            let start = start.and_then(|seconds| Duration::try_from_secs_f64(seconds).ok());
            let turn = kept.as_ref().and_then(|kept| kept.turn);
            self.open = Some(Open {
                item,
                kind,
                keys,
                version,
                kept,
                start,
                resumes,
                speed: settings.playback.remember_speed,
                turn: Orientation::from_exif(turn.unwrap_or_default().into()),
                has_begun: false,
                tracks: Known::New,
                told: false,
            });
            start
        }

        /// Right after the player was told to open the file. The orders count from its first frame
        /// on.
        pub fn opened(&mut self, player: &Player, settings: &Settings) {
            let Some(open) = &self.open else { return };
            let sound = keep::read(|state| state.sound);
            if !std::mem::replace(&mut self.has_volume, true) {
                let kept = sound.filter(|_| settings.is_on("playback.remember_volume"));
                let volume = match kept {
                    Some(sound) => sound.volume.into(),
                    None => settings.number("playback.start_volume"),
                };
                player.command(Order::SetVolume(volume));
                if kept.is_some_and(|sound| sound.muted) {
                    player.command(Order::set("mute", "yes"));
                }
            }
            let speed = match open.speed {
                RememberSpeed::Never => None,
                RememberSpeed::PerFile => open.kept.as_ref().and_then(|kept| kept.speed),
                RememberSpeed::Always => sound.map(|sound| sound.speed),
            };
            if let Some(speed) = speed {
                player.command(Order::SetSpeed(speed.into()));
            }
            let is_film = open.kind == MediaKind::Video;
            match settings.playback.when_paging {
                WhenPaging::Paused if self.paging && is_film => {
                    player.command(Order::Pause(true));
                }
                WhenPaging::Muted if self.paging && is_film => {
                    let is_muted =
                        player.playback().muted || sound.is_some_and(|sound| sound.muted);
                    if self.hush == Hush::No && !is_muted {
                        player.command(Order::set("mute", "yes"));
                        self.hush = Hush::Asked;
                    }
                }
                _ => {
                    if self.unhush() {
                        player.command(Order::set("mute", "no"));
                    }
                }
            }
        }

        /// How the user has turned the film.
        pub fn turn(&self) -> Orientation {
            self.open.as_ref().map(|open| open.turn).unwrap_or_default()
        }

        pub fn set_turn(&mut self, turn: Orientation) {
            if let Some(open) = &mut self.open {
                open.turn = turn;
            }
        }

        /// Whether the sound was off only because of the way here. It is on from now on.
        pub fn unhush(&mut self) -> bool {
            std::mem::take(&mut self.hush) != Hush::No
        }

        /// Notes how loud it is and where the file is left.
        pub fn note(&mut self, now: &Playback) {
            let Some(open) = &self.open else { return };
            if self.early || now.stage != Stage::Ready {
                return;
            }
            let sound = Sound {
                volume: now.volume,
                muted: now.muted && self.hush == Hush::No,
                speed: match open.speed {
                    RememberSpeed::Always => now.speed,
                    _ => 1.0,
                },
            };
            if keep::read(|state| state.sound != Some(sound)) {
                keep::change(|state| state.sound = Some(sound));
            }
            let Some(keys) = &open.keys else { return };
            let is_long = open.kind == MediaKind::Video
                || now.duration.is_some_and(|length| length >= LONG_SOUND);
            let is_worth = |length: Duration| {
                now.position > tune::RESUME_SECONDS.seconds()
                    && now.position < length.mul_f64(NEARLY_OVER)
            };
            let old = open.kept.as_ref();
            let seconds = if !open.resumes || !open.has_begun {
                old.and_then(|old| old.seconds)
            } else if is_long && now.duration.is_some_and(is_worth) {
                Some(now.position.as_secs_f64())
            } else {
                None
            };
            let speed = match open.speed {
                RememberSpeed::PerFile => {
                    Some(now.speed).filter(|speed| (speed - 1.0).abs() > 0.005)
                }
                _ => old.and_then(|old| old.speed),
            };
            let place = FilePlace {
                key: keys.file.clone(),
                size: open.version.map(|(size, _)| size),
                date: open.version.and_then(|(_, date)| date),
                seconds,
                speed,
                turn: Some(open.turn.exif()).filter(|turn| *turn != 1),
            };
            let is_empty = place.is_empty();
            let is_known = keep::read(|state| match state.progress.file(&keys.file) {
                Some(known) => *known == place,
                None => {
                    let old = place.size.and_then(|size| {
                        // Under its old name.
                        state.progress.moved(size, place.date)
                    });
                    is_empty && old.is_none()
                }
            });
            if !is_known {
                keep::change(|state| state.progress.note(place));
            }
        }

        /// Once per frame while a file is open. Returns whether the device has just gone.
        fn step(
            &mut self,
            now: &Playback,
            cx: &SyncCx<'_>,
            device: &str,
            orders: &mut Vec<Order>,
        ) -> bool {
            let Some(open) = &mut self.open else {
                return false;
            };
            open.has_begun |= !now.position.is_zero();
            self.hush = match self.hush {
                Hush::Asked if now.muted => Hush::Yes,
                // By the user.
                Hush::Yes if !now.muted => Hush::No,
                hush => hush,
            };
            if open.version.is_none()
                && let Some((size, date)) = version(cx.engine, open.item)
            {
                open.version = Some((size, date));
                if open
                    .kept
                    .take_if(|kept| !kept.is_of(Some(size), date))
                    .is_some()
                    && open.start.is_some()
                {
                    // Another file under the same name.
                    orders.push(Order::SeekTo {
                        to: 0.0,
                        exact: true,
                    });
                }
                if open.kept.is_none() && open.start.is_none() && open.keys.is_some() {
                    open.kept = kept_elsewhere((size, date));
                    let seconds = open.kept.as_ref().and_then(|kept| kept.seconds);
                    let start = seconds.filter(|_| open.resumes);
                    if let Some(seconds) = start {
                        orders.push(Order::SeekTo {
                            to: seconds,
                            exact: true,
                        });
                        self.resumed = Duration::try_from_secs_f64(seconds).ok();
                    }
                }
            }
            open.follow_tracks(now, cx.now, orders);

            let mut is_gone = false;
            if let Some(list) = now.watched.get("audio-device-list") {
                let is_there = device.is_empty()
                    || device == "auto"
                    || playback::devices(list).iter().any(|one| one.name == device);
                if is_there {
                    if self.missing.take().is_some_and(|missing| missing == device) {
                        orders.push(Order::run(&["ao-reload"]));
                    }
                    open.told = false;
                } else {
                    self.missing = Some(device.to_owned());
                    is_gone = !std::mem::replace(&mut open.told, true);
                }
            }
            if is_gone {
                orders.push(Order::Pause(true));
            }

            let noted = *self.noted.get_or_insert(cx.now);
            if now.is_playing() && cx.now.saturating_duration_since(noted) >= NOTE_EVERY {
                self.noted = Some(cx.now);
                self.note(now);
            }
            is_gone
        }
    }

    impl Open {
        /// Chooses the tracks that the last film of the folder had, and notes what the user chooses.
        fn follow_tracks(&mut self, now: &Playback, at: Instant, orders: &mut Vec<Order>) {
            let tracks = &now.about.tracks;
            let folder = self.keys.as_ref().map(|keys| &keys.folder);
            let Some(folder) = folder.filter(|_| self.kind == MediaKind::Video) else {
                return;
            };
            if tracks.is_empty() {
                return;
            }
            let chosen = |kind| {
                let mut tracks = tracks.iter();
                let track = tracks.find(|track| track.kind == kind && track.chosen);
                track.map(|track| track.id)
            };
            let subtitles = chosen(TrackKind::Subtitle).filter(|_| now.subtitles_shown);
            let is: Tracks = (chosen(TrackKind::Audio), subtitles);
            let before = match &self.tracks {
                Known::New => {
                    let kept = keep::read(|state| state.progress.folder(folder).cloned());
                    let kept = kept.unwrap_or_default();
                    let mut wanted = is;
                    let audio = kept.audio.and_then(|one| find(now, TrackKind::Audio, &one));
                    if let Some(id) = audio.filter(|id| Some(*id) != is.0) {
                        orders.push(Order::SetAudio(id));
                        wanted.0 = Some(id);
                    }
                    if let Some(choice) = kept.subtitles {
                        let id = find(now, TrackKind::Subtitle, &choice);
                        if id != is.1 && (id.is_some() || choice.number == 0) {
                            orders.push(Order::SetSubtitle(id));
                            wanted.1 = id;
                        }
                    }
                    self.tracks = Known::Asked(wanted, at);
                    return;
                }
                Known::Asked(wanted, since) => {
                    if is == *wanted || at.saturating_duration_since(*since) > TRACKS_COME {
                        self.tracks = Known::Is(is);
                    }
                    return;
                }
                Known::Is(before) => *before,
            };
            if is == before {
                return;
            }
            self.tracks = Known::Is(is);
            let choice = |kind, id: Option<i64>| {
                let track = tracks
                    .iter()
                    .find(|track| track.kind == kind && Some(track.id) == id);
                track.map(|track| TrackChoice {
                    number: track.id,
                    language: track.language.clone(),
                    title: track.title.clone(),
                })
            };
            let audio = choice(TrackKind::Audio, is.0).filter(|_| is.0 != before.0);
            let subtitles = choice(TrackKind::Subtitle, is.1).unwrap_or_default();
            let folder = folder.clone();
            keep::change(|state| {
                let kept = state.progress.folder(&folder).cloned();
                let mut kept = kept.unwrap_or_else(|| FolderTracks {
                    key: folder,
                    ..FolderTracks::default()
                });
                kept.audio = audio.or(kept.audio);
                if is.1 != before.1 {
                    kept.subtitles = Some(subtitles);
                }
                state.progress.choose(kept);
            });
        }
    }

    /// The track of this film that is most like the chosen one.
    fn find(now: &Playback, kind: TrackKind, choice: &TrackChoice) -> Option<i64> {
        if choice.number == 0 {
            return None;
        }
        let of_kind = || now.about.tracks.iter().filter(|track| track.kind == kind);
        let same =
            of_kind().find(|one| one.language == choice.language && one.title == choice.title);
        let found = if choice.language.is_none() && choice.title.is_none() {
            of_kind().find(|one| one.id == choice.number && one.language.is_none())
        } else {
            same.or_else(|| {
                let language = choice.language.as_ref()?;
                of_kind().find(|one| one.language.as_ref() == Some(language))
            })
        };
        found.map(|track| track.id)
    }

    pub(super) fn follow(window: &mut WindowState, cx: &SyncCx<'_>) {
        let is_viewing = window.mode != Mode::Browser && window.focus.is_some();
        let film = &mut window.viewer.film;
        film.places().viewing = window.set.filter(|_| is_viewing);
        let Some(now) = film.playback().filter(|now| now.stage == Stage::Ready) else {
            return;
        };
        let settings = Arc::clone(&window.settings);
        let device = &settings.playback.device;
        let mut orders = Vec::new();
        let is_gone = film.places().step(&now, cx, device, &mut orders);
        for order in orders {
            film.order(order);
        }
        if let Some(start) = film.places().resumed.take() {
            let text = t!("playback-resumed", time = text::duration(start));
            let notice = Notice::new(text).action(t!("playback-start-over"));
            window.offers.say(notice, Command::new("playback.start"));
            window.dirty |= Dirty::CHROME;
        }
        if is_gone {
            let notice = Notice::new(t!("playback-device-gone"));
            let command = Command {
                arg: Some("auto".into()),
                ..Command::new("playback.set_device")
            };
            let notice = notice.action(t!("playback-device-use-auto"));
            window.offers.say(notice, command);
            window.dirty |= Dirty::CHROME;
        }
    }
}
