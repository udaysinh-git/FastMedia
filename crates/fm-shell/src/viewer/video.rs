//! Video and sound in the viewer.
//!
//! The controller shows [`Film::playback`], which is cheap enough for every pass of egui, and acts
//! through the commands of `commands/playback.rs`. The position moves on without waking the window,
//! so `controls.rs` asks for a pass while a timeline is visible. `audio.rs` draws what a song has
//! instead of a picture.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use fm_core::{
    Cancel, DecodeError, FormatId, GridSource as _, ItemId, MediaKind, Orientation, SetId, Size,
};
use fm_engine::{Engine, ItemView};
use fm_gpu::{Rect, wgpu};
use fm_scene::{DrawCx, Filter, FrameCx, MediaQuad, MediaSurface, Next, RoundedClip, SurfaceFrame};
use fm_ui::controller::{Control, ControlAction, ControlMenu, ControlSlider, Track as Line};
use fm_ui::theme::{icon, radius};
use fm_ui::timeline::TimelineModel;
use fm_ui::widgets::MenuEntry;
use fm_ui::{ControllerModel, controller, t, text};
use fm_video::{
    Command as Order, Options, Playback, Player, Stage as Phase, Track, TrackKind, Wake,
};
use winit::event::MouseButton;

use super::audio;
use super::controls::{Playing, Readout, button};
use super::image::{SWIPE, Swipe};
use super::{Side, Stage, SyncCx, ViewerState};
use crate::commands::{Command, Contexts, Outcome};
use crate::media::{Handled, MediaView, PointerEvent, PointerKind, ViewCx};
use crate::redraw::Dirty;
use crate::state::{Mode, WindowState};

/// mpv gets a new size when it has been the same for this long.
const RESIZE_AFTER: Duration = Duration::from_millis(100);
/// A wheel that has moved on to a video goes further while its notches follow this closely.
const WHEEL_CARRIES: Duration = Duration::from_millis(400);
/// A film goes on where it was left when it was watched for longer than this, and not to its end.
const WORTH_RESUMING: Duration = Duration::from_secs(60);
const NEARLY_OVER: f64 = 0.95;
const SPEEDS: [f32; 8] = [0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 3.0];

/// The player of a window and what it plays. The player starts with the first video or sound and
/// then stays for the next ones.
#[derive(Default)]
pub(crate) struct Film {
    /// Asks for a frame from any thread.
    wake: Option<Wake>,
    player: Option<Rc<Player>>,
    /// The item that plays.
    item: Option<(ItemId, PathBuf)>,
    /// Of the item.
    kind: Option<MediaKind>,
    /// Where files were left, until the window closes.
    left: HashMap<PathBuf, Duration>,
    /// The picture view, which comes back after the film.
    parked: Option<Box<dyn MediaView>>,
    /// What the interface knows.
    seen: Playback,
}

impl Film {
    pub fn set_wake(&mut self, wake: impl Fn() + Send + Sync + 'static) {
        self.wake = Some(Arc::new(wake));
    }

    /// `None` while no video and no sound is in the viewer.
    pub fn playback(&self) -> Option<Playback> {
        let player = self.player.as_ref().filter(|_| self.item.is_some())?;
        Some(player.playback())
    }

    /// `None` while no video and no sound is in the viewer.
    pub fn kind(&self) -> Option<MediaKind> {
        self.kind.filter(|_| self.item.is_some())
    }

    /// For the controller, which has nothing to do before a file opens and after a failure.
    pub fn playing(&self) -> Playing {
        let open = |now: &Playback| matches!(now.stage, Phase::Opening | Phase::Ready);
        let Some(now) = self.playback().filter(open) else {
            return Playing::default();
        };
        Playing {
            any: true,
            is_sound: self.kind == Some(MediaKind::Audio),
            runs: now.is_playing(),
            position: now.position,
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
            Readout::Subtitles => {
                let track = chosen(TrackKind::Subtitle).filter(|_| now.subtitles_shown);
                t!("playback-subtitles-now", track = name(track))
            }
            Readout::Resumed(at) => t!("playback-resumed", time = text::duration(at)),
        })
    }

    /// Notes where the file is left.
    fn remember(&mut self) {
        let (Some((_, path)), Some(player)) = (&self.item, &self.player) else {
            return;
        };
        let now = player.playback();
        let Some(length) = now.duration.filter(|_| now.stage == Phase::Ready) else {
            return;
        };
        if now.position > WORTH_RESUMING && now.position < length.mul_f64(NEARLY_OVER) {
            self.left.insert(path.clone(), now.position);
        } else {
            self.left.remove(path);
        }
    }

    pub fn is_playing(&self) -> bool {
        self.playback().is_some_and(|now| now.is_playing())
    }

    pub fn order(&self, order: Order) -> Outcome {
        let Some(player) = self.player.as_ref().filter(|_| self.item.is_some()) else {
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

/// Ends the film, for instance because the browser is shown.
pub(super) fn leave(viewer: &mut ViewerState) {
    viewer.film.remember();
    if viewer.film.item.take().is_none() {
        return;
    }
    if let Some(player) = &viewer.film.player {
        player.stop();
    }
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

/// The file in focus when it is a video or a sound. One of a server has its address in place of the
/// path.
fn wanted(window: &WindowState, engine: &Engine) -> Option<(ItemId, MediaKind, PathBuf)> {
    let item = window.focus.filter(|_| window.mode != Mode::Browser)?;
    let set = engine.snapshot(window.set?)?;
    let kind = set.row(item)?.kind;
    let at = set.store.location(item.slot)?;
    if !is_film(kind) || at.member.is_some() {
        return None;
    }
    let path = match at.path.as_local() {
        Some(path) => path.to_owned(),
        None => engine.servers().url(&at)?.into(),
    };
    Some((item, kind, path))
}

/// Plays what is in focus. Returns false when that is no film.
pub(super) fn sync(window: &mut WindowState, cx: &SyncCx<'_>) -> bool {
    let wanted = wanted(window, cx.engine);
    let viewer = &mut window.viewer;
    let Some((item, kind, path)) = wanted else {
        leave(viewer);
        return false;
    };
    let film = &mut viewer.film;
    let Some(player) = film.player.clone().or_else(|| start(film)) else {
        return false;
    };
    let is_new = film.item.as_ref().is_none_or(|(_, old)| *old != path);
    if is_new {
        film.remember();
        let start = film.left.get(&path).copied();
        load(&player, cx.engine, window.set, item, &path, start);
        if let Some(start) = start {
            viewer.controls.read_out(Readout::Resumed(start), cx.now);
            window.dirty |= Dirty::CHROME;
        }
        film.seen = Playback::default();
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
            stage: Rc::clone(&viewer.stage),
            kind,
            quad: None,
            wanted: None,
            wheel: is_new.then_some(cx.now),
            moved_on: false,
            swipe: Swipe::default(),
        };
        let old = viewer.view.replace(Box::new(view));
        if let Some(old) = old.filter(|old| !is_film(old.kind())) {
            film.parked = Some(old);
        }
        window.dirty |= Dirty::CHROME;
    }

    let mut playback = player.playback();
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

fn load(
    player: &Player,
    engine: &Engine,
    set: Option<SetId>,
    item: ItemId,
    path: &Path,
    start: Option<Duration>,
) {
    let start = start.unwrap_or_default();
    let set = set.and_then(|set| engine.snapshot(set));
    let location = set.and_then(|set| set.store.location(item.slot));
    let remote = location.filter(|at| at.path.as_local().is_none());
    let Some(location) = remote else {
        return player.load_at(path, start);
    };
    let servers = engine.servers();
    let extension = path.extension().unwrap_or_default().to_string_lossy();
    let open = move |cancel: &Cancel| servers.read(&location, cancel);
    player.load_source(Arc::new(open), &extension, start);
}

fn start(film: &mut Film) -> Option<Rc<Player>> {
    let wake = film.wake.clone()?;
    match Player::new(Options::default(), wake) {
        Ok(player) => {
            let player = Rc::new(player);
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

/// `1.0`, `1.25`
fn speed_text(speed: f32) -> String {
    let text = format!("{speed:.2}");
    text.strip_suffix('0').unwrap_or(&text).to_owned()
}

fn track_name(track: &Track) -> String {
    match (&track.title, &track.language) {
        (Some(title), Some(language)) => t!(
            "playback-track-language",
            title = title.as_str(),
            language = language.as_str()
        ),
        (Some(name), None) | (None, Some(name)) => name.clone(),
        (None, None) => t!("playback-track", number = track.id.to_string()),
    }
}

/// The controller of a film or a song.
fn model(now: &Playback, kind: MediaKind) -> ControllerModel {
    let chapters = &now.about.chapters;
    let timeline = Line {
        model: TimelineModel {
            position: now.position,
            length: now.duration.unwrap_or_default(),
            cached: Vec::new(),
            chapters: chapters
                .iter()
                .map(|chapter| (chapter.at, chapter.title.clone()))
                .collect(),
            loop_points: now.loop_points,
        },
        scrub: "playback.scrub_to",
        seek: "playback.seek_to",
        step: "playback.seek",
        notch: 5.0,
    };
    let mut play = button(
        "playback.toggle",
        if now.is_playing() {
            icon::PAUSE_FILL
        } else {
            icon::PLAY_FILL
        },
    );
    play.large = true;
    play.title = if now.is_playing() {
        text::format("cmd-playback-pause", &[])
    } else {
        text::format("cmd-playback-play", &[])
    };
    let volume = ControlSlider {
        command: "playback.set_volume",
        step: "playback.volume",
        notch: 2.0,
        title: t!("playback-volume"),
        value: now.volume,
        range: 0.0..=100.0,
        idle: now.muted,
    };
    let mut controls = vec![
        Control::Button(button("nav.previous", icon::SKIP_BACK)),
        Control::Button(play),
        Control::Button(button("nav.next", icon::SKIP_FORWARD)),
        Control::Gap,
        Control::Button(button("playback.mute", controller::volume_icon(now.muted))),
        Control::Slider(volume),
        Control::Gap,
        Control::Menu(speed_menu(now.speed)),
        Control::Fill,
    ];
    if !chapters.is_empty() {
        controls.push(Control::Menu(chapter_menu(now)));
    }
    if kind == MediaKind::Video {
        controls.push(Control::Menu(subtitle_menu(now)));
    }
    controls.push(Control::Menu(audio_menu(now)));
    ControllerModel {
        timeline: Some(timeline),
        controls,
    }
}

fn speed_menu(speed: f32) -> ControlMenu {
    let entry = |one: f32| {
        let title = t!("playback-times", value = speed_text(one));
        let action = ControlAction::with("playback.set_speed", one);
        MenuEntry::item(action, title).checked((one - speed).abs() < 0.005)
    };
    ControlMenu {
        title: t!("playback-speed"),
        text: t!("playback-times", value = speed_text(speed)),
        icon: None,
        entries: SPEEDS.into_iter().map(entry).collect(),
    }
}

fn chapter_menu(now: &Playback) -> ControlMenu {
    let chapters = &now.about.chapters;
    let current = chapters.iter().rposition(|one| one.at <= now.position);
    let entry = |(index, chapter): (usize, &fm_video::Chapter)| {
        let title = chapter.title.clone();
        let number = (index + 1).to_string();
        let title = title.unwrap_or_else(|| t!("playback-chapter", number = number));
        let action = ControlAction::with("playback.seek_to", chapter.at.as_secs_f64());
        MenuEntry::item(action, title)
            .key(text::duration(chapter.at))
            .checked(current == Some(index))
    };
    ControlMenu {
        title: t!("playback-chapters"),
        text: t!("playback-chapters"),
        icon: Some(icon::LIST),
        entries: chapters.iter().enumerate().map(entry).collect(),
    }
}

fn track_entries(
    now: &Playback,
    kind: TrackKind,
    command: &'static str,
) -> Vec<MenuEntry<ControlAction>> {
    let is_shown = kind == TrackKind::Audio || now.subtitles_shown;
    let tracks = now.about.tracks.iter().filter(|track| track.kind == kind);
    let entry = |track: &Track| {
        let action = ControlAction::with(command, track.id);
        MenuEntry::item(action, track_name(track)).checked(track.chosen && is_shown)
    };
    tracks.map(entry).collect()
}

fn subtitle_menu(now: &Playback) -> ControlMenu {
    const COMMAND: &str = "playback.set_subtitle";
    let tracks = track_entries(now, TrackKind::Subtitle, COMMAND);
    let off = ControlAction::with(COMMAND, 0);
    let entries = if tracks.is_empty() {
        vec![MenuEntry::item(off, t!("playback-no-subtitles")).disabled("")]
    } else {
        let mut all = now.about.tracks.iter();
        let is_on = now.subtitles_shown
            && all.any(|track| track.kind == TrackKind::Subtitle && track.chosen);
        let off = MenuEntry::item(off, t!("playback-off")).checked(!is_on);
        [off].into_iter().chain(tracks).collect()
    };
    ControlMenu {
        title: t!("playback-subtitles"),
        text: t!("playback-subtitles"),
        icon: Some(icon::SUBTITLES),
        entries,
    }
}

fn audio_menu(now: &Playback) -> ControlMenu {
    const COMMAND: &str = "playback.set_audio";
    let mut entries = track_entries(now, TrackKind::Audio, COMMAND);
    if entries.is_empty() {
        let none = ControlAction::with(COMMAND, 0);
        entries.push(MenuEntry::item(none, t!("playback-no-sound")).disabled(""));
    }
    ControlMenu {
        title: t!("playback-audio"),
        text: t!("playback-audio"),
        icon: Some(icon::MUSIC_NOTE),
        entries,
    }
}

/// The sides of the stored picture for those of the upright one, and the other way round.
fn turned([width, height]: [u32; 2], orientation: Orientation) -> [u32; 2] {
    match orientation {
        Orientation::Rotate90 | Orientation::Rotate270 => [height, width],
        _ => [width, height],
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
        let mut stage = self.stage.borrow_mut();
        let camera = &mut stage.camera;
        let overflows = camera.overflows() != [false; 2];
        match event.kind {
            PointerKind::Wheel { x: 0, y } if event.modifiers.is_empty() => {
                let carried = self
                    .wheel
                    .is_some_and(|last| event.time.saturating_duration_since(last) < WHEEL_CARRIES);
                if !carried {
                    self.wheel = None;
                    return Handled::No;
                }
                self.wheel = Some(event.time);
                if !std::mem::replace(&mut self.moved_on, true) {
                    let way = if y < 0 { "nav.next" } else { "nav.previous" };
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
        let now = self.player.playback();
        match now.stage {
            Phase::Opening | Phase::Ready => model(&now, self.kind),
            Phase::Idle | Phase::Failed(_) => ControllerModel::default(),
        }
    }
}

impl MediaSurface for VideoView {
    fn prepare(&mut self, cx: &mut FrameCx<'_>) -> Next {
        // A frame was drawn, so the item in focus is the one of this view.
        self.moved_on = false;
        let playback = self.player.playback();
        self.quad = None;
        if playback.size.is_none() {
            return Next::Idle;
        }
        let dst = self.place();
        let upright = [dst.width as u32, dst.height as u32];
        let size = turned(upright, playback.orientation);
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
                let is_exact = frame.size == size;
                MediaQuad {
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
