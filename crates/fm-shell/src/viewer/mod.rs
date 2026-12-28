//! The viewer: title strip contents, canvas, status line and error states.

#[cfg(feature = "video")]
mod audio;
mod camera;
pub(crate) mod controls;
mod document;
pub(crate) mod edges;
mod fetch;
mod image;
#[cfg(feature = "model3d")]
pub(crate) mod model;
pub(crate) mod morph;
pub(crate) mod moves;
mod overlay;
mod page;
mod strip;
#[cfg(feature = "video")]
pub(crate) mod video;

// Joined in parts.rs. docs/research/09-viewer-batches-ownership.md says who fills which.
mod anim_bar;
mod compare;
pub(crate) mod context;
mod document_look;
mod document_outline;
mod document_text;
mod episodes;
#[cfg(feature = "video")]
mod film_click;
#[cfg(feature = "video")]
mod film_menus;
#[cfg(feature = "video")]
pub(crate) mod film_picture;
mod folder_walk;
pub(crate) mod go_to;
mod inspect;
mod lyrics;
mod mini;
#[cfg(feature = "model3d")]
pub(crate) mod model_clips;
mod model_parts;
#[cfg(feature = "model3d")]
pub(crate) mod model_shot;
#[cfg(feature = "model3d")]
mod model_tools;
mod parts;
#[cfg(feature = "video")]
pub(crate) mod queue;
mod region;
pub(crate) mod remember;
mod shuffle;
mod silence;
mod sleep;
pub(crate) mod slideshow;
#[cfg(feature = "video")]
mod song_tags;
mod stats;
#[cfg(feature = "video")]
pub(crate) mod subtitle_room;
pub(crate) mod tools;

use fm_core::tune;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use fm_canvas::{
    CanvasOptions, CanvasPicture, Checkerboard, Enlarge, FitMode, FramePlayer, ImageCanvas,
    ViewTransform,
};
use fm_config::{CanvasColor, DefaultFit, Settings};
use fm_core::{
    DecodeError, Demand, DemandMode, FocusItem, FocusNeed, GridSource as _, ItemId, ListState,
    MediaKind, Orientation, Size, Uploader as _, VfsErrorKind,
};
use fm_engine::{Engine, Event, ItemView};
use fm_gpu::{Rect, TexturePool};
use fm_motion::{MotionMode, Step};
use fm_platform::StripButton;
use fm_scene::SurfaceStore as _;
use fm_ui::Theme;
use fm_ui::t;
use fm_ui::theme::Canvas;
use fm_ui::widgets::{Notice, Notices};

use crate::commands::{Command, CommandId};
use crate::info::{Info, InfoCx};
use crate::media::MediaView;
use crate::places;
use crate::redraw::Dirty;
use crate::screen::{ScreenCx, ScreenOut};
use crate::state::{Mode, WindowState};

pub(crate) use anim_bar::speed_text;
pub(crate) use parts::contexts;

pub(crate) use camera::{Camera, Side, fit_view, notch};
pub(crate) use strip::{height as strip_height, strip_layout, strip_layout_of, window_buttons};

/// The last picture stays this long while the next one is on its way.
const KEEP_LAST: Duration = Duration::from_millis(100);
const LOADING_AFTER: Duration = Duration::from_millis(400);
/// Without a movement of the pointer for this long, the strip drops all but name and counter, and
/// the pointer hides in full screen.
const CALM_AFTER: Duration = Duration::from_secs(2);
/// Name and counter in full screen after a change of the item.
const NAME_FOR: Duration = Duration::from_millis(1500);
/// The values of single pixels have room from this zoom on.
const HEX_FROM: f64 = 48.0;

pub(crate) const PAN: CommandId = CommandId("view.pan");

/// The part of [`WindowState`] that only the viewer changes.
#[derive(Default)]
pub struct ViewerState {
    /// The item on screen. `None` in the browser and before the first file is known.
    pub view: Option<Box<dyn MediaView>>,
    /// Waits here for the first picture of the engine, then `view` owns it.
    pub(crate) canvas: Option<ImageCanvas>,
    pub(crate) stage: Rc<RefCell<Stage>>,
    /// Draws a frame when the next picture of an animation has arrived.
    pub(crate) wake: Option<fm_engine::Wake>,
    /// The player and the video or sound that is in the viewer.
    #[cfg(feature = "video")]
    pub(crate) film: video::Film,
    #[cfg(feature = "model3d")]
    pub(crate) model: model::Models,
    pub(crate) moves: moves::Moves,
    pub(crate) pages: document::Pages,
    pub(crate) controls: controls::Controls,
    pub(crate) parts: parts::Parts,
    pub(crate) panels: edges::Panels,
    pub(crate) info: Info,
    pub(crate) options: ViewOptions,
    pub(crate) notices: Notices,
    /// Notices that no frame has seen yet.
    told: Vec<Notice>,
    /// What is wrong with the item, before it is shown and afterwards. It goes with the item.
    about_item: Option<Notice>,
    about_shown: Option<u64>,
    /// Several files were opened together.
    pub(crate) selection: bool,
    /// The button of the strip under the pointer, where the system watches it.
    pub(crate) hover: Option<StripButton>,
    /// Where the pointer was when it asked for the command that runs now. `None` for a key.
    pub(crate) anchor: Option<[f32; 2]>,
    /// The way of the last pan by key, which goes on while the key is held.
    pub(crate) pan: Option<Side>,
    /// The command comes from a key that is held.
    pub(crate) is_repeat: bool,
    pub(crate) maximized: bool,
    /// Name of the item, for the window and until the set is there.
    pub(crate) title: String,
    /// Why nothing was opened in an empty window.
    pub(crate) failed: Option<String>,
    pointer: Option<Pointer>,
    /// The item in focus and when it came.
    focused: Option<(ItemId, Instant)>,
    /// The item that the camera belongs to.
    shown: Option<ItemId>,
    /// Size of an item whose file nobody has read yet, from its thumbnail.
    guess: Option<(ItemId, Size)>,
    /// The item whose damage was reported.
    reported: Option<ItemId>,
    /// Orientations that the user has changed, until the window closes.
    turns: HashMap<ItemId, Orientation>,
    named: Option<Instant>,
    zoomed: Option<Instant>,
    look: Look,
}

/// What the commands change and the image view draws. Both live on the interface thread, and
/// neither holds the borrow for longer than one call.
#[derive(Default)]
pub(crate) struct Stage {
    pub camera: Camera,
    pub picture: Option<CanvasPicture>,
    pub options: CanvasOptions,
    /// Plays `picture` when it is animated.
    pub frames: Option<FramePlayer>,
}

/// Choices that stay from item to item.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ViewOptions {
    pub wrap: bool,
    pub canvas: Canvas,
    pub behind: Behind,
    /// In full screen. `None` for the one of the window.
    pub full: Option<Canvas>,
    pub strip: bool,
    /// Of [`strip::ITEMS`], those that show.
    pub strip_items: [bool; 4],
    pub status: Status,
    /// See `transition::pointer`.
    pub drag_to_close: bool,
}

impl Default for ViewOptions {
    fn default() -> Self {
        Self {
            wrap: true,
            canvas: Canvas::default(),
            behind: Behind::default(),
            full: Some(Canvas::Black),
            strip: true,
            strip_items: [true; 4],
            status: Status::default(),
            drag_to_close: false,
        }
    }
}

impl ViewOptions {
    /// Behind pictures and films.
    pub fn canvas_color(&self, full_screen: bool, theme: &Theme) -> [u8; 3] {
        let full = self.full.filter(|_| full_screen);
        full.unwrap_or(self.canvas).color(theme)
    }
}

/// Behind transparent pixels.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Behind {
    #[default]
    Checkerboard,
    Black,
    White,
    Canvas,
}

impl Behind {
    pub fn next(self) -> Self {
        match self {
            Self::Checkerboard => Self::Black,
            Self::Black => Self::White,
            Self::White => Self::Canvas,
            Self::Canvas => Self::Checkerboard,
        }
    }

    fn board(self, canvas: [u8; 3]) -> Checkerboard {
        match self {
            Self::Checkerboard if is_light(canvas) => Checkerboard::Light,
            Self::Checkerboard => Checkerboard::Dark,
            Self::Black => Checkerboard::Plain([0x00; 3]),
            Self::White => Checkerboard::Plain([0xFF; 3]),
            Self::Canvas => Checkerboard::Plain(canvas),
        }
    }
}

/// The text at the lower left in full screen.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Status {
    #[default]
    Off,
    Name,
    Full,
}

impl Status {
    pub fn next(self) -> Self {
        match self {
            Self::Off => Self::Name,
            Self::Name => Self::Full,
            Self::Full => Self::Off,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Pointer {
    at: [f32; 2],
    moved: Instant,
    /// False in the title strip too, where the system keeps the movements for itself.
    inside: bool,
}

/// What the interface shows by the time and not by a command. A change needs a pass of egui.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Look {
    /// Nothing but the name and the counter in the strip.
    calm: bool,
    /// A hidden strip lies over the picture, since the pointer is at the upper edge.
    strip_over: bool,
    no_pointer: bool,
    named: bool,
    loading: bool,
    full_screen: bool,
    notice: bool,
    /// For the values of the pixels, which move with the picture.
    view: Option<ViewTransform>,
}

/// What a frame passes to [`sync`].
pub(crate) struct SyncCx<'a> {
    pub engine: &'a Engine,
    pub textures: Option<&'a TexturePool>,
    pub viewport: Rect,
    /// Physical pixels per point.
    pub scale: f32,
    pub canvas: [u8; 3],
    pub step: Step,
    pub now: Instant,
}

impl ViewerState {
    /// Takes over the settings when the program has read them.
    /// `old` is what the window has followed so far. What the user has changed in this window alone
    /// stays until its own setting changes.
    pub(crate) fn configure(&mut self, settings: &Settings, old: Option<&Settings>) {
        self.options.wrap = settings.viewer.wrap_at_end;
        self.options.drag_to_close = settings.viewer.drag_to_close;
        self.options.canvas = match settings.appearance.canvas {
            CanvasColor::Theme => Canvas::Theme,
            CanvasColor::Black => Canvas::Black,
            CanvasColor::Dark => Canvas::Dark,
            CanvasColor::MidGrey => Canvas::MidGrey,
            CanvasColor::Light => Canvas::Light,
            CanvasColor::White => Canvas::White,
        };
        #[cfg(feature = "video")]
        self.film.configure(settings);
        remember::configured(self, settings);
        let items = settings.list("viewer.strip_items");
        self.options.strip_items = strip::ITEMS.map(|name| items.iter().any(|item| item == name));
        self.options.full = remember::canvas_named(&settings.text("appearance.canvas_full_screen"));
        let mut stage = self.stage.borrow_mut();
        stage.options.enlarge = match settings.text("image.smoothing").as_str() {
            "smooth" => Enlarge::Smooth,
            "sharp" => Enlarge::Sharp,
            _ => Enlarge::Auto,
        };
        if old.is_none_or(|old| old.image != settings.image) {
            stage.options.pixel_grid = settings.image.pixel_grid;
        }
        if old.is_some_and(|old| old.viewer.fit == settings.viewer.fit) {
            return;
        }
        stage.camera.start_with(match settings.viewer.fit {
            DefaultFit::Actual => FitMode::Actual,
            DefaultFit::Shrink => FitMode::Shrink,
            DefaultFit::All => FitMode::All,
            DefaultFit::Fill => FitMode::Fill,
            DefaultFit::Width => FitMode::Width,
            DefaultFit::Height => FitMode::Height,
        });
    }

    /// Says something in the next frame.
    pub(crate) fn say(&mut self, notice: Notice) {
        self.told.push(notice);
    }

    /// Takes back what was said last and is not on screen yet.
    pub(crate) fn unsay(&mut self) {
        self.told.pop();
    }

    /// The pointer has moved. Returns true when the interface was calm and has to come back.
    pub(crate) fn pointer_moved(&mut self, at: [f32; 2], scale: f32, now: Instant) -> bool {
        self.pointer = Some(Pointer {
            at,
            moved: now,
            inside: true,
        });
        let look = &self.look;
        let at_top = at[1] < strip::height(scale);
        let look = *look;
        self.controls.pointer_moved(at, now)
            || self.panels.notices(Some(at), scale)
            || look.calm
            || look.no_pointer
            || (!self.options.strip && at_top != look.strip_over)
    }

    pub(crate) fn pointer_left(&mut self) {
        if let Some(pointer) = &mut self.pointer {
            pointer.inside = false;
        }
    }

    pub(crate) fn is_moving(&self) -> bool {
        self.stage.borrow().camera.is_moving()
    }

    /// A model is not there yet, of which the engine knows nothing.
    #[cfg(feature = "automation")]
    pub(crate) fn is_loading(&self) -> bool {
        #[cfg(feature = "model3d")]
        let is_loading = self.model.is_loading();
        #[cfg(not(feature = "model3d"))]
        let is_loading = false;
        is_loading
    }

    pub(crate) fn fit(&self) -> FitMode {
        self.stage.borrow().camera.fit()
    }

    /// A set was opened in the window.
    pub(crate) fn opened(&mut self) {
        self.failed = None;
        self.focused = None;
    }

    /// The next picture is another one, so the last one does not stay for a moment.
    pub(crate) fn forget_picture(&mut self) {
        self.stage.borrow_mut().picture = None;
        self.shown = None;
    }

    /// Where the pointer is, unless it has left the window.
    pub(crate) fn pointer_at(&self) -> Option<[f32; 2]> {
        let pointer = self.pointer.as_ref().filter(|pointer| pointer.inside);
        pointer.map(|pointer| pointer.at)
    }

    /// Shows the name in full screen for a moment.
    pub(crate) fn name_shown(&mut self, now: Instant) {
        self.named = Some(now);
    }

    /// Shows the zoom in the strip for a moment.
    pub(crate) fn zoom_shown(&mut self, now: Instant) {
        self.zoomed = Some(now);
    }

    /// Goes to another page of the item in focus. Returns false when it has no such page.
    pub(crate) fn turn_page(&mut self, item: ItemId, to: moves::To, now: Instant) -> bool {
        if !self.pages.turn(item, to) {
            return false;
        }
        // Like another picture, but the last page stays on screen until this one is there.
        self.focused = None;
        self.shown = None;
        self.name_shown(now);
        true
    }

    /// Whether the camera shows the item in focus.
    pub(crate) fn has_picture(&self) -> bool {
        self.shown.is_some() && self.shown == self.focused.map(|(item, _)| item)
    }

    /// Replaces the error of the engine, which knows pictures only, with that of the view.
    #[cfg_attr(
        not(any(feature = "video", feature = "model3d")),
        expect(unused_variables)
    )]
    pub(crate) fn correct(&self, item: Option<ItemId>, view: &mut ItemView) {
        #[cfg(feature = "video")]
        self.film.correct(item, view);
        #[cfg(feature = "model3d")]
        self.model.correct(item, view);
    }

    /// How the stored pixels of the picture on screen are turned, by the file and by the user.
    pub(crate) fn orientation(&self) -> Orientation {
        self.stage.borrow().camera.view().orient
    }

    /// Turns or flips the picture on screen. The file changes when the user saves it.
    pub(crate) fn turn(&mut self, turn: Orientation) -> bool {
        let Some(item) = self.shown.filter(|_| self.has_picture()) else {
            return false;
        };
        if !self.parts.tools.may_turn(item) {
            return false;
        }
        let mut stage = self.stage.borrow_mut();
        let orient = stage.camera.turn(turn);
        let file = stage.picture.as_ref();
        let file = file.map(|picture| (picture.orientation, picture.key.source));
        drop(stage);
        self.parts.tools.turned(item, turn, file);
        self.turns.insert(item, orient);
        true
    }
}

/// Whether other files must not take the place of what the window shows.
pub(crate) fn is_busy(window: &WindowState) -> bool {
    // A song goes on in no other window, so the next one may replace it.
    #[cfg(feature = "video")]
    if window.viewer.film.kind() == Some(MediaKind::Video) && window.viewer.film.is_playing() {
        return true;
    }
    tools::save::is_unsaved(window)
}

pub(crate) fn is_light([r, g, b]: [u8; 3]) -> bool {
    u32::from(r) * 3 + u32::from(g) * 6 + u32::from(b) > 1280
}

/// The area of the picture in a window of `size` physical pixels: all of it below the title strip.
/// Also used for the first frame, so that the picture does not move when the interface arrives.
pub(crate) fn canvas_region(window: &WindowState, size: [f32; 2], scale: f32) -> Rect {
    let top = if window.full_screen || !window.viewer.options.strip {
        0.0
    } else {
        strip::height(scale)
    };
    let all = Rect::new(0.0, top, size[0], (size[1] - top).max(1.0));
    window.viewer.panels.cut(all, scale)
}

/// Runs inside a pass of egui, in every mode with a viewer. Everything it shows is an
/// `egui::Area` of order `Middle` or higher, so the marker split puts it into the chrome layer.
pub fn draw(ui: &mut egui::Ui, cx: &ScreenCx<'_>, out: &mut ScreenOut) {
    let ctx = ui.ctx().clone();
    let size = ctx.content_rect().size() * cx.scale;
    let region = canvas_region(cx.window, [size.x, size.y], cx.scale);
    out.regions.canvas = Some(region);
    let item = cx.window.focus.map(|item| cx.engine.view(item));
    let mut item = item.unwrap_or_default();
    cx.window.viewer.correct(cx.window.focus, &mut item);
    let facts = Facts::new(cx.window, cx.engine, &item);
    if cx.window.mode != Mode::Browser {
        overlay::pixels(&ctx, cx, &item, region);
        page::show(&ctx, cx, &item, &facts, region, out);
        controls::readout(&ctx, cx, region);
        controls::show(&ctx, cx, region, out);
        parts::show(ui, cx, out);
    }
    let has_title = cx.window.mode != Mode::Browser && edges::show(&ctx, cx, &item, &facts, out);
    if cx.window.full_screen {
        overlay::status(&ctx, cx, &facts, region);
    } else if !has_title {
        strip::show(&ctx, cx, &facts, out);
    }
    if cx.window.mode != Mode::Browser {
        fetch::show(&ctx, cx, &item, region);
    }
    if cx.window.mode != Mode::Browser {
        crate::files::progress::over(&ctx, cx, region, out);
    }
    overlay::drop_hint(&ctx, cx);
    crate::files::show(ui, cx, out);
    places::show(ui, cx, out);
    let look = &cx.window.viewer.look;
    ctx.set_cursor_icon(if look.no_pointer {
        egui::CursorIcon::None
    } else {
        cx.window.viewer.parts.tools.cursor()
    });
}

/// What strip and status line say about the item in focus.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Facts {
    pub name: String,
    pub folder: String,
    pub counter: Option<String>,
    /// `Page 3 of 12`
    pub page: Option<String>,
    /// As it is on screen, after a turn of the user.
    pub size: Option<Size>,
    zoom: Option<f64>,
    pub bytes: Option<u64>,
    /// What a model consists of, in place of size and zoom.
    pub stats: Vec<String>,
    gone: bool,
}

impl Facts {
    pub(crate) fn new(window: &WindowState, engine: &Engine, item: &ItemView) -> Self {
        let set = window.set.and_then(|set| engine.snapshot(set));
        let (Some(set), Some(focus)) = (set, window.focus) else {
            return Self {
                name: window.viewer.title.clone(),
                ..Self::default()
            };
        };
        let row = set.row(focus);
        let location = set.store.location(focus.slot);
        let remote = location.as_ref().filter(|at| at.path.as_local().is_none());
        let remote = remote.and_then(|at| {
            let path = at.path.to_string_lossy();
            Some(path.rsplit('/').nth(1)?.to_owned())
        });
        let path = location.as_ref().and_then(|at| at.path.as_local());
        let folder = path.and_then(|path| path.parent()).map(|folder| {
            let name = folder.file_name().unwrap_or(folder.as_os_str());
            name.to_string_lossy().into_owned()
        });
        let complete = !matches!(set.state, ListState::Listing { .. });
        let counter = set.index_of(focus).map(|index| {
            if window.viewer.selection {
                t!(
                    "view-selection",
                    position = (index + 1).to_string(),
                    total = set.len().to_string()
                )
            } else {
                fm_ui::text::counter(index + 1, set.len(), complete)
            }
        });
        let stage = window.viewer.stage.borrow();
        let shown = window.viewer.has_picture();
        // The size of a cover says nothing about the song.
        #[cfg(feature = "video")]
        let shown = shown && window.viewer.film.kind() != Some(fm_core::MediaKind::Audio);
        #[cfg(feature = "model3d")]
        let (shown, stats) = {
            let model = &window.viewer.model;
            (shown && !model.is_open(), model.stats())
        };
        #[cfg(not(feature = "model3d"))]
        let stats = Vec::new();
        Self {
            stats,
            name: row.map(|row| row.name.to_owned()).unwrap_or_default(),
            folder: folder.or(remote).unwrap_or_default(),
            counter,
            page: window.viewer.pages.text(focus),
            size: if shown {
                Some(stage.camera.picture())
            } else {
                item.full_size
            },
            zoom: shown.then(|| stage.camera.zoom()),
            bytes: row.and_then(|row| row.size),
            gone: set.index_of(focus).is_none(),
        }
    }

    /// `6000 x 4000`
    pub(crate) fn dimensions(&self) -> Option<String> {
        let size = self.size?;
        Some(fm_ui::text::dimensions(size.width, size.height))
    }

    /// `21%`, with a decimal below 10.
    pub(crate) fn percent(&self) -> Option<String> {
        let percent = self.zoom? * 100.0;
        let text = if percent < 9.95 {
            format!("{percent:.1}")
        } else {
            format!("{percent:.0}")
        };
        Some(t!("view-percent", value = text))
    }
}

/// Takes in one event of the engine, for instance a set that was opened or better pixels. The loop
/// calls it for every window after `Engine::drain`.
pub fn event(window: &mut WindowState, event: &Event, _engine: &Engine) {
    match event {
        Event::ItemReady { item, .. } | Event::ItemFailed { item, .. } => {
            if window.focus == Some(*item) {
                window.dirty |= Dirty::MEDIA | Dirty::CHROME;
            }
        }
        Event::SetChanged { set, .. } => {
            if window.set == Some(*set) {
                window.dirty |= Dirty::CHROME;
            }
        }
        Event::ThumbsReady { set } => {
            if window.set == Some(*set) && window.viewer.panels.visible().is_some() {
                window.dirty |= Dirty::CHROME;
            }
        }
        Event::Notice(fm_engine::Notice::SubsystemFailed { name }) => {
            window
                .viewer
                .say(Notice::new(t!("view-part-failed", name = *name)));
            window.dirty |= Dirty::CHROME;
        }
        _ => {}
    }
}

/// The earliest of several times.
#[derive(Default)]
struct Wake(Option<Instant>);

impl Wake {
    fn at(&mut self, at: Option<Instant>) {
        self.0 = self.0.into_iter().chain(at).min();
    }

    /// Whether `length` since `start` is over. Asks to be woken then.
    fn over(&mut self, start: Instant, length: Duration, now: Instant) -> bool {
        let end = start + length;
        if now < end {
            self.at(Some(end));
        }
        now >= end
    }
}

/// Makes the viewer fit `WindowState::focus` and the time: names the picture to draw, moves the
/// camera and lets things go that have been there long enough. The loop calls it in each frame
/// before the pass of egui and before `MediaSurface::prepare`, so it is cheap when nothing has
/// changed. Returns when it needs a pass without an input.
pub(crate) fn sync(window: &mut WindowState, cx: &SyncCx<'_>) -> Option<Instant> {
    let mut wake = Wake::default();
    let now = cx.now;
    if window.mode != Mode::Browser {
        wake.at(moves::update(window, cx.engine, now));
        sync_picture(window, cx, &mut wake);
        sync_motion(window, cx);
    } else {
        #[cfg(feature = "model3d")]
        model::leave(&mut window.viewer);
        #[cfg(feature = "video")]
        video::step_aside(&mut window.viewer);
    }
    sync_controls(window, cx, &mut wake);
    parts::follow(window, cx, &mut wake);
    sync_info(window, cx, &mut wake);
    let old = window.viewer.look;
    let look = look(window, cx, &mut wake);
    let viewer = &mut window.viewer;
    for notice in std::mem::take(&mut viewer.told) {
        viewer.notices.push(notice, now);
        window.dirty |= Dirty::CHROME;
    }
    if window.offers.tell(&mut viewer.notices, now) {
        window.dirty |= Dirty::CHROME;
    }
    if let Some(notice) = viewer.about_item.take() {
        let has_button = notice.action.is_some();
        let number = viewer.notices.push(notice, now);
        if has_button {
            window.offers.offer(number, Command::new("view.reload"));
        }
        viewer.about_shown = Some(number);
        window.dirty |= Dirty::CHROME;
    }
    let was_empty = viewer.notices.is_empty();
    let sleep = viewer.notices.step(now, cx.step);
    let fades = sleep == Some(Duration::ZERO);
    let look = Look {
        notice: fades,
        ..look
    };
    // The last frame of a fade has to be drawn as well.
    if fades {
        window.dirty |= Dirty::FLIGHT;
    }
    if look != old || fades || old.notice || was_empty != viewer.notices.is_empty() {
        window.dirty |= Dirty::CHROME;
    }
    wake.at(sleep.map(|sleep| now + sleep));
    window.viewer.look = look;
    wake.0
}

/// Whether something without a playback has buttons for the lower edge.
fn has_controller(window: &WindowState) -> bool {
    let view = window.viewer.view.as_ref();
    view.is_some_and(|view| match view.kind() {
        MediaKind::Video | MediaKind::Audio => false,
        // Asked in each frame, so it does not make all the buttons for it.
        MediaKind::Image => window.viewer.stage.borrow().picture.is_some(),
        _ => !view.controller().controls.is_empty(),
    })
}

fn sync_controls(window: &mut WindowState, cx: &SyncCx<'_>, wake: &mut Wake) {
    #[cfg(feature = "video")]
    let playing = window.viewer.film.playing();
    #[cfg(not(feature = "video"))]
    let playing = controls::Playing::default();
    let playing = if playing.any {
        playing
    } else {
        anim_bar::playing(&window.viewer)
    };
    let playing = controls::Playing {
        any: (playing.any || has_controller(window))
            && window.mode != Mode::Browser
            && !window.flights.is_active(),
        ..playing
    };
    let viewer = &mut window.viewer;
    let pointer = viewer.pointer_at();
    let time = (cx.now, cx.step);
    let (changed, fades) =
        viewer
            .controls
            .step(playing, pointer, cx.viewport, cx.scale, time, wake);
    if changed {
        window.dirty |= Dirty::CHROME;
    }
    if fades {
        window.dirty |= Dirty::FLIGHT;
    }
}

/// Reads more about the item while the info panel or the whole status line shows.
fn sync_info(window: &mut WindowState, cx: &SyncCx<'_>, wake: &mut Wake) {
    wake.at(window.viewer.panels.wake);
    let viewer = &mut window.viewer;
    if viewer.info.poll() {
        window.dirty |= Dirty::CHROME;
    }
    let is_open = viewer.panels.edges.is_open(fm_ui::edge::Side::Right);
    let has_status = window.full_screen && viewer.options.status == Status::Full;
    if let Some(focused) = viewer.focused
        && (is_open || has_status)
        && matches!(window.mode, Mode::Viewer { .. })
    {
        let set = window.set.and_then(|set| cx.engine.snapshot(set));
        let engine = cx.engine;
        let info = InfoCx {
            engine,
            set: set.as_deref(),
            counts: is_open,
        };
        wake.at(viewer.info.follow(info, focused, cx.now));
    }
}

fn sync_picture(window: &mut WindowState, cx: &SyncCx<'_>, wake: &mut Wake) {
    let viewer = &mut window.viewer;
    let since = match (viewer.focused, window.focus) {
        (Some((known, since)), Some(item)) if known == item => since,
        (_, Some(item)) => {
            viewer.focused = Some((item, cx.now));
            viewer.reported = None;
            viewer.about_item = None;
            if let Some(number) = viewer.about_shown.take() {
                viewer.notices.dismiss(number);
            }
            cx.now
        }
        (_, None) => {
            viewer.focused = None;
            cx.now
        }
    };
    if let (Some(set), Some(item)) = (window.set, window.focus)
        && let Some(row) = cx
            .engine
            .snapshot(set)
            .as_ref()
            .and_then(|set| set.row(item))
        && viewer.title != row.name
    {
        row.name.clone_into(&mut viewer.title);
    }
    // First, so that the picture view is back in its place before a film parks it.
    #[cfg(feature = "model3d")]
    if model::sync(window, cx) {
        return;
    }
    #[cfg(feature = "video")]
    if video::sync(window, cx) {
        return;
    }
    let viewer = &mut window.viewer;
    let mut item = window.focus.map(|item| cx.engine.view(item));
    if let (Some(id), Some(view)) = (window.focus, &item) {
        viewer.pages.follow(id, view, || {
            let set = window.set.and_then(|set| cx.engine.snapshot(set))?;
            set.store.location(id.slot)
        });
        let settings = &window.settings;
        let has_moved = viewer.pages.resume(crate::keep::is_loaded(), |location| {
            remember::document_place(cx.engine, settings, id, location)
        });
        if has_moved {
            viewer.shown = None;
            window.dirty |= Dirty::CHROME;
        }
        // The engine has not heard of the turned page yet.
        let page = viewer.pages.page_of(id);
        item = item.filter(|view| view.surface.is_none_or(|key| key.page == page));
    }
    let item = item.unwrap_or_default();
    let mut stage = viewer.stage.borrow_mut();
    stage.camera.set_viewport(cx.viewport);
    stage.options.background = viewer.options.behind.board(cx.canvas);

    if viewer.view.is_none()
        && viewer.canvas.is_some()
        && let (Some(_), Some(textures)) = (window.focus, cx.textures)
    {
        // Until then the first picture of the program stays on screen.
        let ready = match &item.surface {
            Some(key) => textures.frame(key).is_some(),
            None => item.error.is_some(),
        };
        if let Some(canvas) = viewer.canvas.take_if(|_| ready) {
            let view = image::ImageView::new(canvas, Rc::clone(&viewer.stage));
            viewer.view = Some(Box::new(view));
        }
    }

    match (window.focus, item.surface, item.full_size) {
        (Some(id), Some(key), Some(full_size)) => {
            let picture = CanvasPicture {
                key,
                orientation: item.orientation,
                full_size,
            };
            if viewer.parts.tools.is_saved(id, key.source) {
                viewer.turns.remove(&id);
            }
            let orient = viewer.turns.get(&id).copied();
            let orient = orient.unwrap_or(item.orientation);
            let is_new = viewer.shown != Some(id);
            let size = picture.shown_size(orient);
            stage.camera.show(size, orient, is_new);
            stage.picture = Some(picture);
            viewer.shown = Some(id);
            if stage.frames.as_ref().is_some_and(|f| !f.belongs_to(&key)) {
                stage.frames = None;
            }
            if item.is_animated
                && stage.frames.is_none()
                && let (Some(wake), Some(textures)) = (&viewer.wake, cx.textures)
                && let Some(set) = window.set.and_then(|set| cx.engine.snapshot(set))
                && let Some(location) = set.store.location(id.slot)
            {
                let max_side = textures.limits().max_side;
                let frames = cx.engine.animate(location, max_side, Arc::clone(wake));
                let mut player = FramePlayer::new(&key, Box::new(frames));
                let settings = &window.settings;
                let is_calm = crate::settings::motion(settings) != MotionMode::On;
                if is_calm || !settings.image.play_animations {
                    player.toggle();
                }
                stage.frames = Some(player);
            }
        }
        _ if item.error.is_some() || wake.over(since, KEEP_LAST, cx.now) => {
            stage.picture = None;
            stage.frames = None;
            viewer.shown = None;
        }
        _ => {}
    }
    drop(stage);

    if let (Some(id), Some(error), Some(_)) = (window.focus, &item.error, item.surface)
        && viewer.reported != Some(id)
    {
        viewer.reported = Some(id);
        let set = window.set.and_then(|set| cx.engine.snapshot(set));
        let name = set.as_ref().and_then(|set| Some(set.row(id)?.name));
        let name = name.unwrap_or_default();
        let text = match &**error {
            DecodeError::Source(error) if error.kind == VfsErrorKind::NotFound => {
                t!("view-gone", name = name)
            }
            DecodeError::Damaged { .. } => t!("view-damaged-part"),
            _ => t!("view-no-detail"),
        };
        viewer.about_item = Some(Notice::new(text).action(t!("view-try-again")));
    }
}

fn sync_motion(window: &mut WindowState, cx: &SyncCx<'_>) {
    let viewer = &mut window.viewer;
    let mut stage = viewer.stage.borrow_mut();
    let mut moving = stage.camera.step(cx.step);
    if window.held == Some(PAN)
        && let Some(side) = viewer.pan
    {
        let distance = tune::PAN_SPEED.get() as f32 * cx.scale * cx.step.dt;
        moving |= stage.camera.pan(side, distance, false);
    }
    if moving {
        window.dirty |= Dirty::FLIGHT | Dirty::MEDIA;
    }
}

/// How long the pointer rests before it hides.
fn calm_after() -> Duration {
    const NEVER: f64 = 11.0;
    if tune::HIDE_POINTER.get() >= NEVER {
        return Duration::from_secs(24 * 3600);
    }
    tune::HIDE_POINTER.seconds()
}

fn look(window: &WindowState, cx: &SyncCx<'_>, wake: &mut Wake) -> Look {
    let (viewer, now) = (&window.viewer, cx.now);
    let full_screen = window.full_screen;
    let strip = strip::height(cx.scale);
    let pointer = viewer.pointer;
    let mut recent =
        |time: Option<Instant>, length| time.is_some_and(|time| !wake.over(time, length, now));
    let moved = recent(pointer.map(|pointer| pointer.moved), calm_after());
    // The strip takes the movements away as soon as it shows.
    let at_top = pointer.is_some_and(|pointer| pointer.at[1] < strip && (pointer.inside || moved));
    let zoomed = recent(viewer.zoomed, CALM_AFTER);
    let named = recent(viewer.named, NAME_FOR);
    let waits = viewer.view.is_some() && viewer.focused.is_some() && !viewer.has_picture();
    let loading = waits
        && !recent(viewer.focused.map(|(_, since)| since), LOADING_AFTER)
        && window.focus.is_some_and(|item| {
            let mut view = cx.engine.view(item);
            viewer.correct(Some(item), &mut view);
            view.error.is_none()
        });
    let stage = viewer.stage.borrow();
    let view = stage.camera.view();
    #[cfg(feature = "video")]
    let runs = viewer.film.is_playing();
    #[cfg(not(feature = "video"))]
    let runs = false;
    let is_watching = full_screen || runs && viewer.hover.is_none();
    Look {
        calm: !moved && !zoomed && !at_top && viewer.hover.is_none(),
        strip_over: !viewer.options.strip && (at_top || viewer.hover.is_some()),
        no_pointer: is_watching
            && !moved
            && !at_top
            && !viewer.parts.context.is_open()
            && viewer.notices.is_empty()
            && !viewer.controls.is_shown()
            && !pointer.is_some_and(|pointer| viewer.panels.holds(pointer.at, cx.scale)),
        named: full_screen && named && tune::NAME_ON_CHANGE.is_on(),
        loading,
        full_screen,
        notice: false,
        view: Some(view).filter(|view| view.zoom >= HEX_FROM && tune::PIXEL_VALUES.is_on()),
    }
}

/// What the window wants from the engine. `canvas` is in physical pixels. The loop fills in
/// `Demand::rev` and sends the demand when anything else in it has changed.
pub fn demand(window: &WindowState, canvas: Size) -> Option<Demand> {
    let item = window.focus.filter(|_| window.mode != Mode::Browser)?;
    let viewer = &window.viewer;
    let full = viewer.has_picture() && viewer.stage.borrow().camera.needs_full();
    #[cfg(feature = "video")]
    let media_playing = viewer.film.is_playing();
    #[cfg(not(feature = "video"))]
    let media_playing = false;
    let held = window.held.is_some_and(|held| held.0.starts_with("nav."));
    let need = if full {
        FocusNeed::Full
    } else {
        FocusNeed::Fit
    };
    let upcoming = slideshow::upcoming(window).map(|item| FocusItem {
        item,
        page: 0,
        need: FocusNeed::Fit,
    });
    let shown = FocusItem {
        item,
        page: viewer.pages.page_of(item),
        need,
    };
    Some(Demand {
        rev: 0,
        mode: DemandMode::Viewer,
        focus: std::iter::once(shown).chain(upcoming).collect(),
        canvas,
        nav: viewer.moves.nav(held),
        visible: viewer.panels.visible().into_iter().collect(),
        media_playing,
    })
}

#[cfg(test)]
mod tests;
