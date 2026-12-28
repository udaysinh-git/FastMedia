//! Video and sound in the viewer.
//!
//! The controller shows [`Film::playback`], which is cheap enough for every pass of egui, and acts
//! through the commands of `commands/playback`, `film_menus` has its content. The position moves on without waking the window,
//! so `controls.rs` asks for a pass while a timeline is visible. `audio.rs` draws what a song has
//! instead of a picture.

use fm_core::tune;
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use fm_config::Settings;
use fm_core::{
    Cancel, DecodeError, FormatId, GridSource as _, ItemId, Location, MediaKind, Orientation,
    SetSnapshot, Size, VfsError, VfsErrorKind,
};
use fm_engine::{Engine, ItemView};
use fm_gpu::{Rect, wgpu};
use fm_scene::{DrawCx, Filter, FrameCx, MediaQuad, MediaSurface, Next, RoundedClip, SurfaceFrame};
use fm_ui::theme::radius;
use fm_ui::widgets::Notice;
use fm_ui::{ControllerModel, t, text};
use fm_video::{
    Command as Order, OpenSource, Options, Playback, Player, Stage as Phase, Track, TrackKind, Wake,
};
use winit::event::MouseButton;

use super::controls::{Playing, Readout};
use super::film_menus::{self, MenuCx, Turns, speed_text, track_name};
use super::film_picture::{Placed, Shape};
use super::image::{SWIPE, Swipe};
use super::remember::Places;
use super::{Side, Stage, SyncCx, ViewerState, audio, film_click};
use crate::commands::{Command, Contexts, Outcome, playback};
use crate::media::{Handled, MediaView, PointerEvent, PointerKind, ViewCx};
use crate::redraw::Dirty;
use crate::state::{Mode, WindowState};

/// mpv gets a new size when it has been the same for this long.
const RESIZE_AFTER: Duration = Duration::from_millis(100);
/// A wheel that has moved on to a video goes further while its notches follow this closely.
const WHEEL_CARRIES: Duration = Duration::from_millis(400);
/// A seek on a server takes a moment, which is not worth a text.
const WAIT_SAYS: Duration = Duration::from_millis(1500);
/// Shorter gaps pass without a word about how much has come.
const BUFFER_SAYS: Duration = Duration::from_millis(400);

/// The player of a window and what it plays. The player starts with the first video or sound and
/// then stays for the next ones.
#[derive(Default)]
pub(crate) struct Film {
    /// Asks for a frame from any thread.
    wake: Option<Wake>,
    player: Option<Rc<Player>>,
    /// The item that plays.
    item: Option<(ItemId, PathBuf)>,
    /// A song that plays on while the window shows folders or pictures. Never next to `item`.
    aside: Option<(ItemId, PathBuf)>,
    /// Of either.
    kind: Option<MediaKind>,
    /// Where the file is, for opening it again.
    at: Option<Location>,
    /// A song that gave way to a film, and its position.
    interrupted: Option<(File, Duration)>,
    keep_music: bool,
    /// For the menu of a song.
    turns: Rc<Cell<Turns>>,
    /// What is kept about them.
    places: Places,
    shape: Shape,
    /// The properties of mpv that the settings ask for, as they were sent last.
    set: Vec<(&'static str, String)>,
    /// Those that the user has written.
    extra: Vec<String>,
    /// The picture view, which comes back after the film.
    parked: Option<Box<dyn MediaView>>,
    /// What the interface knows.
    seen: Playback,
    /// Since when nothing comes from the server.
    waits: Option<Instant>,
}

/// Something to play.
#[derive(Clone, Debug)]
pub(super) struct File {
    pub item: ItemId,
    pub kind: MediaKind,
    /// A file of a server has its address here.
    pub path: PathBuf,
    pub at: Location,
}

impl File {
    /// `None` for an item that the player does not play.
    pub fn of(engine: &Engine, set: &SetSnapshot, item: ItemId) -> Option<Self> {
        let kind = set.row(item)?.kind;
        let at = set.store.location(item.slot)?;
        if !is_film(kind) || at.member.is_some() {
            return None;
        }
        let path = match at.path.as_local() {
            Some(path) => path.to_owned(),
            None => engine.servers().url(&at)?.into(),
        };
        Some(Self {
            item,
            kind,
            path,
            at,
        })
    }
}

impl Film {
    pub fn set_wake(&mut self, wake: impl Fn() + Send + Sync + 'static) {
        self.wake = Some(Arc::new(wake));
    }

    /// `None` while no video and no sound is in the viewer.
    pub fn playback(&self) -> Option<Playback> {
        let player = self.player.as_ref().filter(|_| self.item.is_some())?;
        Some(self.shape.read(player))
    }

    /// What plays. A file of a server has its address here.
    pub fn file(&self) -> Option<&Path> {
        self.item.as_ref().map(|(_, file)| file.as_path())
    }

    /// Where the file is that plays.
    pub(super) fn location(&self) -> Option<&Location> {
        self.at.as_ref().filter(|_| self.item.is_some())
    }

    /// See [`Player::lend`].
    pub(super) fn lend(&self, name: &str, open: OpenSource) -> Option<Vec<u8>> {
        Some(self.player.as_ref()?.lend(name, open))
    }

    /// Opens a file again that has failed. Returns false for one that plays.
    pub(crate) fn try_again(&mut self) -> bool {
        let is_broken =
            self.item.is_some() && (self.seen.lost || matches!(self.seen.stage, Phase::Failed(_)));
        if is_broken {
            self.places.try_again();
        }
        is_broken
    }

    pub(super) fn wants_no_subtitles(&self) -> bool {
        self.places.wants_no_subtitles()
    }

    /// What plays, in the viewer or aside.
    pub(crate) fn open_file(&self) -> Option<(ItemId, MediaKind, &Path)> {
        let (item, path) = self.item.as_ref().or(self.aside.as_ref())?;
        Some((*item, self.kind?, path))
    }

    /// The same for the state of the player.
    pub(crate) fn state(&self) -> Option<Playback> {
        self.open_file()?;
        Some(self.shape.read(self.player.as_ref()?))
    }

    /// The song that plays while the window shows something else.
    pub(crate) fn music(&self) -> Option<Playback> {
        self.aside.as_ref()?;
        self.state()
    }

    /// Whether the song has its bar in the browser, or gets one when the viewer closes.
    pub(super) fn has_bar(&self) -> bool {
        self.aside.is_some() || self.keeps_on()
    }

    fn keeps_on(&self) -> bool {
        self.keep_music
            && self.kind() == Some(MediaKind::Audio)
            && self
                .playback()
                .is_some_and(|now| now.is_playing() || now.stage == Phase::Opening)
    }

    pub(super) fn waker(&self) -> Option<Wake> {
        self.wake.clone()
    }

    /// Whether a song waits for the end of a film.
    pub(super) fn is_interrupted(&self) -> bool {
        self.interrupted.is_some()
    }

    /// The song that gave way to a film, once that is gone.
    pub(super) fn take_interrupted(&mut self) -> Option<(File, Duration)> {
        let is_free = self.item.is_none() && self.aside.is_none();
        self.interrupted.take_if(|_| is_free)
    }

    /// Opens a file and returns where it goes on.
    fn open(
        &mut self,
        player: &Player,
        engine: &Engine,
        settings: &Settings,
        file: &File,
    ) -> Option<Duration> {
        self.remember();
        let start = self
            .places
            .start(engine, settings, (file.item, file.kind, &file.path));
        if let Some(order) = self.shape.open(self.places.turn(), settings) {
            player.command(order);
        }
        load(player, engine, &file.at, &file.path, start);
        self.places.opened(player, settings);
        self.at = Some(file.at.clone());
        self.kind = Some(file.kind);
        self.seen = Playback::default();
        start
    }

    /// `None` while no video and no sound is in the viewer.
    pub fn kind(&self) -> Option<MediaKind> {
        self.kind.filter(|_| self.item.is_some())
    }

    /// For the controller, which has nothing to do before a file opens and after a failure.
    pub fn playing(&self) -> Playing {
        let open = |now: &Playback| matches!(now.stage, Phase::Opening | Phase::Ready) && !now.lost;
        let Some(now) = self.playback().filter(open) else {
            return Playing::default();
        };
        Playing {
            any: true,
            is_sound: self.kind == Some(MediaKind::Audio),
            runs: now.is_playing(),
            position: now.position,
            full_screen: false,
        }
    }

    /// The text of a readout, with the present value.
    pub fn say(&self, what: Readout) -> Option<String> {
        let now = self.playback()?;
        let chosen = |kind| {
            let mut tracks = now.about.tracks.iter();
            tracks.find(|track| track.kind == kind && track.chosen)
        };
        let name = |track: Option<&Track>| track.map_or_else(|| t!("playback-off"), track_name);
        Some(match what {
            Readout::Volume if now.muted => t!("playback-muted"),
            Readout::Volume => t!("playback-volume-now", value = format!("{:.0}", now.volume)),
            Readout::Speed => t!("playback-speed-now", value = speed_text(now.speed)),
            Readout::Time => {
                let position = text::duration(now.position);
                match now.duration {
                    Some(length) => t!(
                        "playback-time-now",
                        position = position,
                        length = text::duration(length)
                    ),
                    None => position,
                }
            }
            Readout::Audio => t!("playback-audio-now", track = name(chosen(TrackKind::Audio))),
            Readout::Text => return None,
        })
    }

    /// Takes over the settings, also for what plays now.
    pub fn configure(&mut self, settings: &Settings) {
        let set = playback::properties(settings);
        if let Some(player) = &self.player {
            for (name, value) in set.iter().filter(|one| !self.set.contains(one)) {
                player.command(Order::set(name, value));
            }
        }
        self.set = set;
        self.keep_music = settings.playback.keep_music;
        self.turns.set(Turns {
            repeat: settings.playback.repeat,
            shuffle: settings.playback.shuffle,
        });
        self.places.configured();
        let extra = settings.list("advanced.mpv_options");
        if let Some(player) = &self.player {
            for option in extra.iter().filter(|one| !self.extra.contains(one)) {
                follow(player, option);
            }
        }
        self.extra = extra;
    }

    pub(super) fn places(&mut self) -> &mut Places {
        &mut self.places
    }

    pub(crate) fn shape(&self) -> &Shape {
        &self.shape
    }

    /// Turns or mirrors the film, also for the next time.
    pub(crate) fn turn(&mut self, turn: Orientation) -> Outcome {
        if self.kind() != Some(MediaKind::Video) {
            return Outcome::Ignored;
        }
        let turn = self.shape.add_turn(turn);
        self.places.set_turn(turn);
        Outcome::Done
    }

    /// Space turns the sound on when it is off only because of the way to this film.
    pub fn play_or_pause(&mut self) -> Outcome {
        if self.places.unhush() {
            return self.order(Order::set("mute", "no"));
        }
        self.order(Order::TogglePause)
    }

    /// Notes where the file is left.
    pub(super) fn remember(&mut self) {
        if let (Some(_), Some(player)) = (self.item.as_ref().or(self.aside.as_ref()), &self.player)
        {
            self.places.note(&player.playback());
        }
    }

    pub fn is_playing(&self) -> bool {
        self.playback().is_some_and(|now| now.is_playing())
    }

    pub fn order(&self, order: Order) -> Outcome {
        let is_open = self.item.is_some() || self.aside.is_some();
        let Some(player) = self.player.as_ref().filter(|_| is_open) else {
            return Outcome::Ignored;
        };
        player.command(order);
        Outcome::Done
    }

    /// The engine decodes pictures only and calls everything else an error.
    pub fn correct(&self, item: Option<ItemId>, view: &mut ItemView) {
        let Some((playing, path)) = &self.item else {
            return;
        };
        if item != Some(*playing) {
            return;
        }
        view.error = match self.seen.stage {
            Phase::Failed(ref reason) => {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                let format = FormatId::from_name(&name).unwrap_or(FormatId::Unknown);
                Some(Arc::new(DecodeError::unsupported(
                    format,
                    reason.to_string(),
                )))
            }
            Phase::Ready if self.seen.lost => Some(Arc::new(DecodeError::Source(VfsError {
                source: Some(t!("places-error-lost").into()),
                ..VfsErrorKind::ConnectionLost.into()
            }))),
            _ => None,
        };
    }

    /// Whether a sound without any picture plays.
    pub fn is_sound(&self) -> bool {
        self.item.is_some() && self.seen.stage == Phase::Ready && self.seen.size.is_none()
    }

    /// Views of the old device are of no use. The film plays on.
    pub fn device_lost(&mut self) {
        self.parked = None;
    }
}

/// The window shows something else, for instance the browser. A film ends there, and a song that
/// plays goes on.
pub(super) fn step_aside(viewer: &mut ViewerState) {
    let film = &mut viewer.film;
    if film.item.is_none() {
        return;
    }
    if film.keeps_on() {
        film.remember();
        film.aside = film.item.take();
        put_back(viewer);
    } else {
        stop(viewer);
    }
}

/// Ends whatever plays.
pub(super) fn leave(viewer: &mut ViewerState) {
    viewer.film.interrupted = None;
    stop(viewer);
}

fn stop(viewer: &mut ViewerState) {
    let film = &mut viewer.film;
    film.remember();
    let was_shown = film.item.take().is_some();
    if film.aside.take().is_none() && !was_shown {
        return;
    }
    if let Some(player) = &viewer.film.player {
        player.stop();
    }
    if was_shown {
        put_back(viewer);
    }
}

/// The picture view comes back in place of that of the film.
fn put_back(viewer: &mut ViewerState) {
    viewer.film.seen = Playback::default();
    if viewer
        .view
        .as_ref()
        .is_some_and(|view| is_film(view.kind()))
    {
        viewer.view = viewer.film.parked.take();
    }
    viewer.shown = None;
}

fn is_film(kind: MediaKind) -> bool {
    matches!(kind, MediaKind::Video | MediaKind::Audio)
}

/// The file in focus when it is a video or a sound.
fn wanted(window: &WindowState, engine: &Engine) -> Option<File> {
    let item = window.focus.filter(|_| window.mode != Mode::Browser)?;
    let set = engine.snapshot(window.set?)?;
    File::of(engine, &set, item)
}

/// Plays a song while the window shows something else. `rest` is the position where it waits for
/// the user.
pub(super) fn play_aside(
    window: &mut WindowState,
    engine: &Engine,
    file: &File,
    rest: Option<Duration>,
) {
    let film = &mut window.viewer.film;
    let Some(player) = film.player.clone().or_else(|| start(film)) else {
        return;
    };
    film.open(&player, engine, &window.settings, file);
    film.aside = Some((file.item, file.path.clone()));
    if let Some(rest) = rest {
        film.order(Order::SeekTo {
            to: rest.as_secs_f64(),
            exact: true,
        });
        film.order(Order::Pause(true));
    }
    window.dirty |= Dirty::BROWSER | Dirty::CHROME;
}

/// Opens the file that has come into focus while nobody sees the window, which draws no frames then.
pub(super) fn play_unseen(window: &mut WindowState, engine: &Engine) {
    let Some(file) = wanted(window, engine) else {
        return;
    };
    let film = &mut window.viewer.film;
    if let Some(player) = film.player.clone() {
        film.open(&player, engine, &window.settings, &file);
        film.item = Some((file.item, file.path));
    }
}

/// Plays what is in focus. Returns false when that is no film.
pub(super) fn sync(window: &mut WindowState, cx: &SyncCx<'_>) -> bool {
    let wanted = wanted(window, cx.engine);
    let viewer = &mut window.viewer;
    let Some(file) = wanted else {
        step_aside(viewer);
        return false;
    };
    let File {
        item, kind, path, ..
    } = file.clone();
    let is_slideshow = viewer.parts.slideshow.is_on();
    let film = &mut viewer.film;
    let Some(player) = film.player.clone().or_else(|| start(film)) else {
        return false;
    };
    if film.aside.is_some() {
        film.remember();
        let position = player.playback().position;
        let song = film.aside.take();
        if kind == MediaKind::Audio {
            // The same song just gets its picture back.
            film.item = song;
            film.interrupted = None;
        } else if let (Some((item, path)), Some(at)) = (song, film.at.clone()) {
            let kind = MediaKind::Audio;
            let song = File {
                item,
                kind,
                path,
                at,
            };
            film.interrupted = Some((song, position));
        }
    }
    let is_new = film.places.again() || film.item.as_ref().is_none_or(|(_, old)| *old != path);
    if is_new {
        let comes_by_itself = is_slideshow || film.places.is_going_on();
        let start = film.open(&player, cx.engine, &window.settings, &file);
        if !comes_by_itself && !window.settings.is_on("playback.autoplay") {
            player.command(Order::Pause(true));
        }
        if let Some(start) = start {
            let text = t!("playback-resumed", time = text::duration(start));
            let notice = Notice::new(text).action(t!("playback-start-over"));
            window.offers.say(notice, Command::new("playback.start"));
            window.dirty |= Dirty::CHROME;
        }
        viewer.shown = None;
        let mut stage = viewer.stage.borrow_mut();
        // The picture view would show it again for a moment.
        stage.picture = None;
    }
    film.item = Some((item, path));
    film.kind = Some(kind);
    let has_view = viewer.view.as_ref().is_some_and(|view| view.kind() == kind);
    if is_new || !has_view {
        let view = VideoView {
            player: Rc::clone(&player),
            shape: film.shape.clone(),
            turns: Rc::clone(&film.turns),
            stage: Rc::clone(&viewer.stage),
            kind,
            quad: None,
            wanted: None,
            wheel: is_new.then_some(cx.now),
            moved_on: false,
            swipe: Swipe::default(),
            placed: None,
            before: None,
        };
        let old = viewer.view.replace(Box::new(view));
        if let Some(old) = old.filter(|old| !is_film(old.kind())) {
            film.parked = Some(old);
        }
        window.dirty |= Dirty::CHROME;
    }

    film.shape.update(&player);
    let mut playback = film.shape.read(&player);
    let mut stage = viewer.stage.borrow_mut();
    stage.camera.set_viewport(match kind {
        // The camera looks at the cover only.
        MediaKind::Audio => audio::places(cx.viewport, cx.scale).cover,
        _ => cx.viewport,
    });
    if let Some([width, height]) = playback.upright_size() {
        let is_other = viewer.shown != Some(item);
        let size = Size::new(width, height);
        stage.camera.show(size, Orientation::Normal, is_other);
        viewer.shown = Some(item);
    }
    playback.position = Duration::ZERO;
    if playback != film.seen {
        film.seen = playback;
        window.dirty |= Dirty::CHROME;
    }
    true
}

fn load(player: &Player, engine: &Engine, at: &Location, path: &Path, start: Option<Duration>) {
    let start = start.unwrap_or_default();
    if at.path.as_local().is_some() {
        return player.load_at(path, start);
    }
    let location = at.clone();
    let servers = engine.servers();
    let extension = path.extension().unwrap_or_default().to_string_lossy();
    let open = move |cancel: &Cancel| servers.read(&location, cancel);
    player.load_source(Arc::new(open), &extension, start);
}

/// How much of what it waits for has come, in percent. `None` before the first of it.
fn buffered(state: Option<&str>) -> Option<u8> {
    let percent: f32 = state?.parse().ok()?;
    (1.0..100.0).contains(&percent).then_some(percent as u8)
}

/// Says that the server is the reason when nothing moves. Once per frame.
pub(super) fn follow_wait(window: &mut WindowState, cx: &SyncCx<'_>, wake: &mut super::Wake) {
    let viewer = &mut window.viewer;
    let film = &mut viewer.film;
    let waits = film.seen.waits && !film.seen.lost && !film.seen.paused && film.item.is_some();
    if !waits {
        film.waits = None;
        return;
    }
    let since = *film.waits.get_or_insert(cx.now);
    if wake.over(since, BUFFER_SAYS, cx.now) {
        let watched = &film.seen.watched;
        let percent = watched.get(playback::BUFFERED).map(String::as_str);
        // A server that sends nothing at all is another matter.
        let says = match buffered(percent) {
            Some(percent) => t!("playback-buffering", percent = percent.to_string()),
            None if wake.over(since, WAIT_SAYS, cx.now) => t!("playback-waiting"),
            None => return,
        };
        viewer.controls.tell(says, cx.now);
        // The text goes by itself, so it is said again while it lasts.
        wake.at(Some(cx.now + WAIT_SAYS));
        window.dirty |= Dirty::CHROME;
    }
}

/// An option from the settings, such as `deband=yes`. mpv reports a wrong one and goes on.
fn follow(player: &Player, option: &str) {
    let (name, value) = option.split_once('=').unwrap_or((option, "yes"));
    player.command(Order::run(&["set", name.trim(), value.trim()]));
}

fn start(film: &mut Film) -> Option<Rc<Player>> {
    let wake = film.wake.clone()?;
    let set = film.set.iter();
    let options = Options {
        mpv: set
            .map(|(name, value)| ((*name).to_owned(), value.clone()))
            .collect(),
        watch: playback::watched(),
    };
    match Player::new(options, wake) {
        Ok(player) => {
            let player = Rc::new(player);
            for option in &film.extra {
                follow(&player, option);
            }
            film.player = Some(Rc::clone(&player));
            Some(player)
        }
        Err(error) => {
            tracing::error!(%error, "cannot start the player");
            None
        }
    }
}

/// Draws the newest frame of the player as one quad.
struct VideoView {
    player: Rc<Player>,
    shape: Shape,
    turns: Rc<Cell<Turns>>,
    stage: Rc<RefCell<Stage>>,
    kind: MediaKind,
    quad: Option<MediaQuad>,
    /// The size that the window needs, and since when.
    wanted: Option<([u32; 2], Instant)>,
    /// The last notch that belonged to the way here.
    wheel: Option<Instant>,
    /// The next item was asked for, and this view is still there.
    moved_on: bool,
    swipe: Swipe,
    /// The place of the last frame, with the number of its cut.
    placed: Option<(u64, Placed)>,
    /// The place before the last cut.
    before: Option<Placed>,
}

impl VideoView {
    /// Where the camera puts the video.
    fn place(&self) -> Rect {
        let stage = self.stage.borrow();
        let (view, size) = (stage.camera.view(), stage.camera.picture());
        let side = |side: u32| ((f64::from(side) * view.zoom) as f32).round().max(1.0);
        let (width, height) = (side(size.width), side(size.height));
        let start = |centre: f64, side: f32| (centre as f32 - side / 2.0).round();
        Rect::new(
            start(view.centre.x, width),
            start(view.centre.y, height),
            width,
            height,
        )
    }
}

/// The part of `rect` inside of `other`.
fn cut(rect: Rect, other: Rect) -> Rect {
    let (x, y) = (rect.x.max(other.x), rect.y.max(other.y));
    let right = (rect.x + rect.width).min(other.x + other.width);
    let bottom = (rect.y + rect.height).min(other.y + other.height);
    Rect::new(x, y, (right - x).max(0.0), (bottom - y).max(0.0))
}

/// The sides of the stored picture for those of the upright one, and the other way round.
fn turned([width, height]: [u32; 2], orientation: Orientation) -> [u32; 2] {
    if orientation.swaps_axes() {
        [height, width]
    } else {
        [width, height]
    }
}

impl MediaView for VideoView {
    fn kind(&self) -> MediaKind {
        self.kind
    }

    fn surface(&mut self) -> &mut dyn MediaSurface {
        self
    }

    fn quad(&self) -> Option<MediaQuad> {
        self.quad.clone()
    }

    fn contexts(&self) -> Contexts {
        Contexts::PLAYBACK
    }

    fn command(&mut self, _: &Command, _: &mut ViewCx<'_>) -> Handled {
        Handled::No
    }

    fn pointer(&mut self, event: &PointerEvent, cx: &mut ViewCx<'_>) -> Handled {
        if let Some(handled) = film_click::pointer(event, cx) {
            return handled;
        }
        let mut stage = self.stage.borrow_mut();
        let camera = &mut stage.camera;
        let overflows = camera.overflows() != [false; 2];
        match event.kind {
            PointerKind::Wheel { x: 0, y } if event.modifiers.is_empty() => {
                let mut carried = self
                    .wheel
                    .is_some_and(|last| event.time.saturating_duration_since(last) < WHEEL_CARRIES);
                if tune::WHEEL_ALWAYS_MOVES.is_on() {
                    self.moved_on &= carried;
                    carried = true;
                }
                if !carried {
                    self.wheel = None;
                    return Handled::No;
                }
                self.wheel = Some(event.time);
                if !std::mem::replace(&mut self.moved_on, true) {
                    let forward = (y < 0) != tune::REVERSE_WHEEL.is_on();
                    let way = if forward { "nav.next" } else { "nav.previous" };
                    cx.commands.push(Command::new(way));
                }
                return Handled::Yes;
            }
            PointerKind::Click(MouseButton::Left) => {
                cx.commands.push(Command {
                    arg: Some("show".into()),
                    ..Command::new("view.controller")
                });
                return Handled::No;
            }
            PointerKind::DragStart(MouseButton::Left) if overflows => {}
            PointerKind::Drag {
                button: MouseButton::Left,
                delta,
            } if overflows => camera.drag(delta),
            PointerKind::DragEnd(MouseButton::Left) => return Handled::Yes,
            PointerKind::Pinch { factor } => {
                camera.pinch(factor.into(), event.position);
                *cx.dirty |= Dirty::CHROME;
            }
            PointerKind::Scroll { delta } if overflows => camera.drag(delta),
            PointerKind::Scroll { delta: [x, _] } => {
                match self.swipe.go(x, SWIPE * cx.scale, event.time) {
                    Some(Side::Right) => cx.commands.push(Command::new("nav.next")),
                    Some(_) => cx.commands.push(Command::new("nav.previous")),
                    None => {}
                }
                return Handled::Yes;
            }
            _ => return Handled::No,
        }
        *cx.dirty |= Dirty::MEDIA;
        Handled::Yes
    }

    fn controller(&self) -> ControllerModel {
        let now = self.shape.read(&self.player);
        match now.stage {
            _ if now.lost => ControllerModel::default(),
            Phase::Opening | Phase::Ready => film_menus::model(&MenuCx {
                turns: self.turns.get(),
                now: &now,
                kind: self.kind,
                shape: &self.shape,
            }),
            Phase::Idle | Phase::Failed(_) => ControllerModel::default(),
        }
    }
}

impl MediaSurface for VideoView {
    fn prepare(&mut self, cx: &mut FrameCx<'_>) -> Next {
        // A frame was drawn, so the item in focus is the one of this view.
        self.moved_on = false;
        self.player.set_gpu(cx.gpu);
        let playback = self.shape.read(&self.player);
        self.quad = None;
        if playback.size.is_none() || playback.lost {
            return Next::Idle;
        }
        let goal = Placed::new(self.place(), self.shape.source());
        let whole = goal.size();
        let size = turned([whole.width, whole.height], playback.orientation);
        let (change, covered) = self.shape.change();
        if let Some((last, placed)) = self.placed
            && last != change
        {
            self.before = Some(placed);
        }
        let before = self.before.filter(|_| covered < 1.0);
        let placed = before.map_or(goal, |before| goal.from(before, covered));
        self.placed = Some((change, placed));
        let dst = placed.shown;
        let since = match self.wanted {
            Some((known, since)) if known == size => since,
            // The first size is needed at once.
            None => cx.time.checked_sub(RESIZE_AFTER).unwrap_or(cx.time),
            _ => cx.time,
        };
        self.wanted = Some((size, since));
        let due = since + RESIZE_AFTER;
        let next = if cx.time >= due {
            self.player.set_output(cx.gpu, size);
            Next::Idle
        } else {
            Next::At(due)
        };
        let clip = match self.kind {
            MediaKind::Audio => RoundedClip {
                rect: cut(dst, audio::places(cx.viewport, cx.scale).cover),
                radius: radius::COVER * cx.scale,
            },
            _ => RoundedClip {
                rect: cx.viewport,
                radius: radius::MEDIA,
            },
        };
        let frame = self.player.frame();
        self.quad = frame
            .filter(|frame| frame.generation == cx.gpu.generation)
            .map(|frame| {
                let is_exact = frame.size == size && placed == goal;
                MediaQuad {
                    src: placed.source(),
                    orient: playback.orientation,
                    clip,
                    filter: if is_exact {
                        Filter::Exact
                    } else {
                        Filter::Smooth
                    },
                    ..MediaQuad::new(frame, dst)
                }
            });
        next
    }

    fn frame(&self) -> Option<SurfaceFrame> {
        self.quad.as_ref().map(|quad| quad.frame.clone())
    }

    /// The compositor draws [`MediaView::quad`].
    fn draw(&self, _: &mut wgpu::RenderPass<'_>, _: &DrawCx<'_>) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stalled_film_says_how_much_has_come() {
        assert_eq!(buffered(Some("40")), Some(40));
        for state in [None, Some("0"), Some("100"), Some("no")] {
            assert_eq!(buffered(state), None);
        }
    }
}
