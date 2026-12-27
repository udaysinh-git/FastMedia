//! Video and sound in the viewer.
//!
//! The controller finds what it shows in [`Film::playback`], which is cheap enough for every pass
//! of egui, and acts through the commands of `commands/playback.rs`. The position moves on without
//! waking the window, so a visible timeline has to ask for its own passes.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use fm_core::{DecodeError, FormatId, GridSource as _, ItemId, MediaKind, Orientation, Size};
use fm_engine::{Engine, ItemView};
use fm_gpu::{Rect, wgpu};
use fm_scene::{DrawCx, Filter, FrameCx, MediaQuad, MediaSurface, Next, RoundedClip, SurfaceFrame};
use fm_ui::ControllerModel;
use fm_ui::controller::{ControlGroup, SliderModel, TimelineModel};
use fm_video::{Command as Order, Options, Playback, Player, Stage as Phase, Wake};
use winit::event::MouseButton;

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

/// The player of a window and what it plays. The player starts with the first video or sound and
/// then stays for the next ones.
#[derive(Default)]
pub(crate) struct Film {
    /// Asks for a frame from any thread.
    wake: Option<Wake>,
    player: Option<Rc<Player>>,
    /// The item that plays.
    item: Option<(ItemId, PathBuf)>,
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

/// The file in focus when it is a video or a sound.
fn wanted(window: &WindowState, engine: &Engine) -> Option<(ItemId, MediaKind, PathBuf)> {
    let item = window.focus.filter(|_| window.mode != Mode::Browser)?;
    let set = engine.snapshot(window.set?)?;
    let kind = set.row(item)?.kind;
    let at = set.store.location(item.slot)?;
    let path: &Path = at.path.as_local().filter(|_| at.member.is_none())?;
    is_film(kind).then(|| (item, kind, path.to_owned()))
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
        player.load(&path);
        film.seen = Playback::default();
        viewer.shown = None;
        let mut stage = viewer.stage.borrow_mut();
        // The picture view would show it again for a moment.
        stage.picture = None;
    }
    film.item = Some((item, path));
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
    stage.camera.set_viewport(cx.viewport);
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
        ControllerModel {
            groups: vec![ControlGroup {
                commands: vec!["nav.previous", "playback.toggle", "nav.next"],
            }],
            sliders: vec![SliderModel {
                command: "playback.set_volume",
                value: now.volume,
                range: 0.0..100.0,
            }],
            timeline: now.duration.map(|length| TimelineModel {
                command: "playback.seek_to",
                position: now.position,
                length,
                cached: Vec::new(),
            }),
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
        let frame = self.player.frame();
        self.quad = frame
            .filter(|frame| frame.generation == cx.gpu.generation)
            .map(|frame| {
                let is_exact = frame.size == size;
                MediaQuad {
                    orient: playback.orientation,
                    clip: RoundedClip {
                        rect: cx.viewport,
                        radius: 0.0,
                    },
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
