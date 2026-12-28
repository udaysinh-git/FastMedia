//! The browser: a folder as a grid with a header and a status bar.
//!
//! Each feature has a file of its own with its state in [`Parts`] and a few functions that this file
//! calls: a height or width in [`sync`], a `show` in [`draw`], an `event`, a `dismiss` for Esc.
//!
//! The border to the flight between a cell and the viewer is two functions, [`open_item`] and
//! [`return_to_grid`]. Both change the mode at once and know the place of the cell in the window.

pub(crate) mod additions;
mod audio_bar;
pub(crate) mod cell;
mod drag;
mod empty;
pub(crate) mod filter;
mod filter_marks;
pub(crate) mod go_to;
mod group;
pub(crate) mod header;
mod list;
pub(crate) mod look;
mod memory;
pub(crate) mod menu;
pub(crate) mod morph;
pub(crate) mod path;
mod preview;
mod regions;
mod scrub;
mod search;
mod status;
mod usual;

use fm_core::tune;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use fm_core::{
    Demand, DemandMode, Direction, FirstScreen, GridSource as _, ItemId, ListState, Nav, SetId,
    SetSnapshot, Size, SurfaceKey, SurfaceStage, ThumbBucket, VfsError, VfsErrorKind, ViewId,
    VisibleRange,
};
use fm_engine::{Command as EngineCommand, Engine, Event, FolderView, Kinds, ThumbState};
use fm_gpu::{Rect, TexturePool};
use fm_scene::ThumbFit;
use fm_ui::grid::{CellFill, CellLook, EDGES, GridLayout, GridState, RenameEvent, Selection};
use fm_ui::t;
use fm_ui::widgets::Message;

use crate::args::remote_url;
use crate::commands::{Command, external};
use crate::files;
use crate::places::{self, PlaceState};
use crate::redraw::Dirty;
use crate::screen::{ScreenCx, ScreenOut};
use crate::sidebar;
use crate::state::{Mode, Origin, WindowState};

pub(crate) use header::KEYS;
pub(crate) use usual::{
    at_start, keep as keep_view, take as take_usual, take_again as take_usual_again,
};

/// Points.
const HEADER: f32 = 40.0;
const STATUS: f32 = 24.0;
/// Index into [`EDGES`] of a new window.
const EDGE: usize = 2;
/// Cells of the first folder, before the window has a size.
const FIRST: usize = 60;
/// The grid is at rest when it has not moved for this long.
const REST: Duration = Duration::from_millis(80);
/// Screens per second from which on no file is opened. Nobody can look at a picture then.
const FLING: f64 = 4.0;
/// Two steps of a scroll are not closer to each other than this.
const REFRESH: Duration = Duration::from_millis(4);
/// A cell without a picture has no icon for this long, since most pictures come before that.
const ICON: Duration = Duration::from_millis(150);
/// Pictures that come this soon after a folder belong to its opening.
const NEW: Duration = Duration::from_millis(200);
/// The folder before stays on screen for this long while a server answers.
const KEEP: Duration = Duration::from_millis(400);

/// On macOS the files of a double click come after the start, and they belong in this window.
const FILES_COME: Duration = Duration::from_millis(500);

/// The part of [`WindowState`] that only the browser changes.
#[derive(Default)]
pub struct BrowserState {
    pub(crate) grid: GridState,
    /// The set that shows `folder`. Another one in the window belongs to files from the system.
    set: Option<SetId>,
    /// An item was opened with a double click, and nobody has asked yet.
    clicked: bool,
    /// The item in the viewer has grown out of the grid, and goes back the same way.
    grows: bool,
    folder: Option<PathBuf>,
    /// What the user wants. [`sync`] sends it when the set in the window is shown in another way.
    pub(crate) view: FolderView,
    /// Went with the folder that was opened last.
    asked: FolderView,
    /// The set in the window is shown like this.
    sent: FolderView,
    /// The choices of the last run were taken over.
    is_usual: bool,
    /// `folder` is new, and no frame has shown it.
    arrived: bool,
    /// Steps away from the usual cell size.
    larger: isize,
    back: Vec<Place>,
    forward: Vec<Place>,
    /// On its way. The old folder stays until the new one is there.
    pending: Option<Pending>,
    /// Has just failed, and the event with the reason comes next.
    failing: Option<Pending>,
    /// A folder of a server that did not open. It stands in place of `folder`.
    trouble: Option<Trouble>,
    /// The list of places lies over the grid of a narrow window.
    pub(crate) sidebar_over: bool,
    pub(crate) is_narrow: bool,
    /// The time of the first frame.
    empty: Option<Instant>,
    /// The window has shown a folder or has been sent to the first one.
    begun: bool,
    /// The last set that has told how its server is doing.
    marked: Option<(SetId, u64)>,
    /// The server on screen, and how often it has come back.
    returned: Option<(String, u64)>,
    /// The folder that did not open is asked for again in the next pass.
    asks_again: bool,
    /// What the listing still has to find.
    restore: Option<Restore>,
    /// The revision of the set in the last frame.
    seen: Option<(SetId, u64)>,
    /// Of the grid, in points of the window.
    area: Option<egui::Rect>,
    /// When a set last came into the grid.
    opened_at: Option<Instant>,
    motion: Motion,
    /// A cell on screen has a picture that was not on the GPU in the last pass.
    waits: bool,
    /// Of the pictures whose thumbnail was there once, in points.
    shapes: HashMap<ItemId, [f32; 2]>,
    sum: Sum,
    #[allow(dead_code, reason = "each part fills its own state")]
    pub(crate) parts: Parts,
}

/// The states of the features, one for each file.
#[derive(Default)]
#[allow(dead_code, reason = "each part fills its own state")]
pub(crate) struct Parts {
    pub additions: additions::State,
    pub audio_bar: audio_bar::State,
    pub cell: cell::State,
    pub drag: drag::State,
    pub filter: filter::State,
    pub go_to: go_to::State,
    pub list: list::State,
    pub menu: menu::State,
    pub path: path::State,
    pub preview: preview::State,
    pub scrub: scrub::State,
    pub search: search::State,
}

/// A folder in the history.
#[derive(Clone, Debug)]
struct Place {
    folder: PathBuf,
    restore: Restore,
}

#[derive(Clone, Debug, Default)]
struct Restore {
    /// Of the item in focus.
    name: Option<String>,
    /// `None` scrolls only as far as the item needs.
    scroll: Option<f64>,
}

#[derive(Clone)]
struct Pending {
    to: Place,
    way: Way,
    /// Where the window was.
    from: Option<Place>,
    since: Instant,
}

struct Trouble {
    pending: Pending,
    error: Arc<VfsError>,
}

/// What a folder does to the history.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Way {
    New,
    Back,
    Forward,
    /// The same folder once more.
    Again,
}

/// How the grid scrolls, for the engine to know which pictures are worth a file.
#[derive(Default)]
struct Motion {
    last: Option<(Instant, f64)>,
    /// Screens per second, negative on the way up.
    speed: f64,
    /// Of the last movement.
    moved: Option<Instant>,
}

impl Motion {
    fn step(&mut self, now: Instant, scroll: f64, height: f64) {
        let last = self.last.replace((now, scroll));
        let Some((then, old)) = last else { return };
        if scroll != old {
            let took = now.saturating_duration_since(then).max(REFRESH);
            let speed = (scroll - old) / height.max(1.0) / took.as_secs_f64();
            // One jump is no movement: the grid stays where it leads to.
            if self.moved.replace(now).is_some() {
                self.speed = (self.speed + speed) / 2.0;
            }
        } else if self.rests_at().is_none_or(|rest| rest <= now) {
            *self = Self {
                last: self.last,
                ..Self::default()
            };
        }
    }

    fn rests_at(&self) -> Option<Instant> {
        self.moved.map(|moved| moved + REST)
    }

    /// In steps, so that not every frame of a scroll has another one. `screen` is in items.
    fn nav(&self, screen: usize) -> Nav {
        let speed = (self.speed.abs() * 2.0).round() / 2.0;
        Nav {
            direction: if self.speed < 0.0 {
                Direction::Backward
            } else {
                Direction::Forward
            },
            items_per_second: (speed * screen as f64) as f32,
            held: speed > FLING,
        }
    }
}

/// Size of the chosen files, which costs a look at each of them.
#[derive(Default)]
struct Sum {
    of: Selection,
    rev: u64,
    bytes: u64,
}

impl BrowserState {
    pub(crate) fn edge(&self) -> f32 {
        let index = EDGE.saturating_add_signed(self.larger);
        EDGES[index.min(EDGES.len() - 1)]
    }

    /// The folder on screen or the one that is about to come.
    pub(crate) fn folder(&self) -> Option<&Path> {
        let trouble = self.trouble.as_ref();
        let wanted = trouble.map(|trouble| &*trouble.pending.to.folder);
        wanted.or(self.folder.as_deref())
    }

    /// Where the user wants to be, also while it is on its way.
    pub(crate) fn target(&self) -> Option<&Path> {
        let pending = self.pending.as_ref();
        let pending = pending.map(|pending| &*pending.to.folder);
        pending.or_else(|| self.folder())
    }

    /// Goes back from a folder that did not open to the one before it.
    pub(crate) fn leave_trouble(&mut self) -> bool {
        self.pending.is_none() && self.folder.is_some() && self.trouble.take().is_some()
    }

    pub(crate) fn can_go(&self, way: Way) -> bool {
        match way {
            Way::Back if self.trouble.is_some() => self.folder.is_some(),
            Way::Back => !self.back.is_empty(),
            Way::Forward => !self.forward.is_empty(),
            Way::New | Way::Again => self.folder().is_some(),
        }
    }

    /// The set was listed for [`visit`].
    pub(crate) fn opened(&mut self, set: SetId) {
        self.trouble = None;
        let Some(Pending { to, way, from, .. }) = self.pending.take() else {
            return;
        };
        match way {
            Way::New => {
                if let Some(from) = from.filter(|from| from.folder != to.folder) {
                    self.back.push(from);
                    self.forward.clear();
                }
            }
            Way::Back => {
                self.back.pop();
                self.forward.extend(from);
            }
            Way::Forward => {
                self.forward.pop();
                self.back.extend(from);
            }
            Way::Again => {}
        }
        self.set = Some(set);
        self.folder = Some(to.folder);
        self.sent.clone_from(&self.asked);
        self.arrived = true;
        self.restore = Some(to.restore);
        self.seen = None;
        self.opened_at = Some(Instant::now());
        self.motion = Motion::default();
        self.shapes.clear();
        self.grid.reset();
    }

    pub(crate) fn failed(&mut self) {
        self.failing = self.pending.take();
    }

    /// The user has moved, so the place from before does not count any more.
    pub(crate) fn moved(&mut self) {
        self.restore = None;
    }

    /// Nothing is on its way.
    pub(crate) fn is_settled(&self) -> bool {
        let is_shown = self.trouble.is_some() || self.view == self.sent;
        self.pending.is_none() && self.restore.is_none() && self.set.is_some() && is_shown
    }

    /// How a folder is to be listed. Goes with the command that opens it.
    pub(crate) fn opening_view(&mut self, folder: &Path) -> FolderView {
        if self.folder.as_deref() != Some(folder) {
            // They belong to one folder.
            self.view.filter.clear();
            self.view.kinds = Kinds::default();
            self.view.subfolders = false;
            memory::prepare(folder, &mut self.view);
        }
        self.asked.clone_from(&self.view);
        self.asked.clone()
    }

    /// The cells that are going to be on screen when the folder on its way is there.
    pub(crate) fn first_screen(&self, scale: f32) -> Option<FirstScreen> {
        let restore = &self.pending.as_ref()?.to.restore;
        let layout = GridLayout {
            len: u32::MAX as usize,
            edge: self.edge(),
            ..*self.grid.layout()
        };
        let items = if layout.width > 0.0 {
            layout.visible(restore.scroll.unwrap_or_default())
        } else {
            0..FIRST
        };
        Some(FirstScreen {
            items,
            bucket: bucket(self.edge() * scale),
        })
    }

    /// A folder has just come, so its pictures may cost more than those of a scroll.
    pub(crate) fn is_new(&self, now: Instant) -> bool {
        let since = self.opened_at.map(|at| now.saturating_duration_since(at));
        since.is_some_and(|since| since < NEW)
    }

    pub(crate) fn waits_for_textures(&self) -> bool {
        self.waits
    }

    /// When the grid counts as standing still. Then a frame tells the engine.
    pub(crate) fn rests_at(&self) -> Option<Instant> {
        self.motion.rests_at()
    }

    /// The index of the cell in the middle of the grid.
    pub(crate) fn middle(&self) -> Option<usize> {
        let area = self.area?;
        let visible = self.grid.visible();
        let middle = (visible.start + visible.end) / 2;
        let at = self.grid.index_at(area, area.center());
        at.or_else(|| (!visible.is_empty()).then_some(middle))
    }

    /// Esc: closes what lies over the grid, then clears the filter, then the selection. Returns
    /// whether there was something to do.
    pub(crate) fn dismiss(&mut self) -> bool {
        if path::dismiss(self)
            || go_to::dismiss(self)
            || search::dismiss(self)
            || filter::dismiss(self)
        {
            return true;
        }
        let had_some = !self.grid.selection.is_empty();
        self.grid.selection.clear();
        had_some
    }
}

/// The set of the folder, unless the window shows another one.
pub(crate) fn current(window: &WindowState, engine: &Engine) -> Option<Arc<SetSnapshot>> {
    shown(&window.browser, window, engine)
}

/// While a pass runs, the browser state is not in the window.
fn shown(
    browser: &BrowserState,
    window: &WindowState,
    engine: &Engine,
) -> Option<Arc<SetSnapshot>> {
    if browser.trouble.is_some() {
        return None;
    }
    let set = browser.set.filter(|set| window.set == Some(*set))?;
    engine.snapshot(set)
}

/// Goes to a folder. The event loop then sends the command to the engine.
pub(crate) fn visit(
    window: &mut WindowState,
    engine: &Engine,
    folder: PathBuf,
    way: Way,
    wanted: Option<String>,
) {
    let set = current(window, engine);
    let focus = window.focus;
    let now = Instant::now();
    let browser = &mut window.browser;
    if let Some(old) = browser.pending.take() {
        places::gave_up(&old.to.folder);
    }
    if places::id_of(&folder).is_some_and(|id| places::state(&id) != PlaceState::Connected) {
        places::connecting(&folder, now);
    }
    let failed = browser.trouble.as_ref().map(|trouble| &trouble.pending);
    let failed = failed.filter(|failed| failed.to.folder == folder);
    if let Some(failed) = failed.filter(|_| matches!(way, Way::New | Way::Again)) {
        let again = Pending {
            since: now,
            ..failed.clone()
        };
        browser.pending = Some(again);
        return;
    }
    let name = focus.and_then(|item| Some(set.as_ref()?.row(item)?.name.to_owned()));
    let from = browser.folder.clone().map(|folder| Place {
        folder,
        restore: Restore {
            name,
            scroll: Some(browser.grid.scroll()),
        },
    });
    let known = match way {
        Way::Back => browser.back.last(),
        Way::Forward => browser.forward.last(),
        Way::Again => from.as_ref(),
        Way::New => None,
    };
    let wanted = Restore {
        name: wanted,
        scroll: None,
    };
    let restore = known.map_or(wanted, |place| place.restore.clone());
    browser.pending = Some(Pending {
        to: Place { folder, restore },
        way,
        from,
        since: now,
    });
}

/// The folder that the history has next.
pub(crate) fn next(window: &WindowState, way: Way) -> Option<PathBuf> {
    let browser = &window.browser;
    match way {
        Way::Back => browser.back.last().map(|place| place.folder.clone()),
        Way::Forward => browser.forward.last().map(|place| place.folder.clone()),
        Way::New | Way::Again => browser.folder().map(Path::to_owned),
    }
}

/// Whether [`visit`] has prepared this folder.
pub(crate) fn expects(window: &WindowState, folder: &Path) -> bool {
    let pending = window.browser.pending.as_ref();
    pending.is_some_and(|pending| pending.to.folder == folder)
}

/// Shows an item in the viewer. `from` is where its picture lies in the grid, in physical pixels of
/// the window: the start of the flight.
pub fn open_item(window: &mut WindowState, item: ItemId, from: Option<Rect>) {
    let by_mouse = std::mem::take(&mut window.browser.clicked);
    window.browser.grows = match tune::MOVE_OPEN.choice() {
        0 => true,
        1 => by_mouse,
        _ => false,
    };
    let from = from.filter(|_| window.browser.grows);
    window.flights.open(item, from);
    window.mode = Mode::Viewer {
        from: Origin::Browser,
    };
    window.focus = Some(item);
    window.browser.moved();
    window.viewer.few.take();
    window.viewer.opened();
    window.viewer.forget_picture();
    window.dirty = Dirty::all();
}

/// Leaves the viewer for the grid, with the item that was seen last in view. Returns where its
/// picture lies in the grid, in physical pixels of the window: the end of the flight.
pub fn return_to_grid(window: &mut WindowState, engine: &Engine, scale: f32) -> Option<Rect> {
    window.mode = Mode::Browser;
    window.dirty = Dirty::all();
    let few = window.viewer.few.take();
    let set = current(window, engine)?;
    let item = window.focus?;
    let index = set.index_of(item)?;
    if window.browser.grows || tune::MOVE_OPEN.choice() == 0 {
        window.flights.close(item);
    } else {
        window.flights.finish();
    }
    let grid = &mut window.browser.grid;
    // One of them may have been in the trash for a while.
    for item in few.into_iter().filter(|item| set.index_of(*item).is_some()) {
        grid.selection.add(item);
    }
    if !grid.selection.contains(item) {
        grid.selection.only(item);
    }
    // A cell that is cut off would leave the end of the flight under the header.
    grid.reveal(index);
    cell_rect(window, engine, item, scale)
}

/// Where the picture of an item lies in the grid, in physical pixels of the window. Also for an
/// item that is off screen. To leave its place empty, set `window.browser.grid.hidden`.
pub fn cell_rect(window: &WindowState, engine: &Engine, item: ItemId, scale: f32) -> Option<Rect> {
    let set = current(window, engine)?;
    let index = set.index_of(item)?;
    let browser = &window.browser;
    let edge = browser.edge() * scale;
    let hint = || Some(hint(engine, item, edge, scale)?.1);
    let shape = browser.shapes.get(&item).copied().or_else(hint);
    let size = cell::look(&set, item, browser.edge(), scale, shape).size;
    let frame = browser.grid.frame(browser.area?, index, size, scale);
    Some(physical(frame, scale))
}

fn physical(rect: egui::Rect, scale: f32) -> Rect {
    Rect::new(
        rect.left() * scale,
        rect.top() * scale,
        rect.width() * scale,
        rect.height() * scale,
    )
}

pub(crate) fn bucket(edge: f32) -> ThumbBucket {
    match edge {
        ..=160.0 => ThumbBucket::Px160,
        ..=320.0 => ThumbBucket::Px320,
        _ => ThumbBucket::Px640,
    }
}

/// The thumbnail of an item when it can be drawn, with its shape in points. `edge` is in physical
/// pixels.
pub(crate) fn thumb(
    engine: &Engine,
    textures: Option<&TexturePool>,
    item: ItemId,
    edge: f32,
    scale: f32,
) -> Option<(SurfaceKey, [f32; 2])> {
    let bucket = bucket(edge);
    let ThumbState::Ready(key) = engine.thumb(item, bucket) else {
        return None;
    };
    let size = textures?.thumb_size(&key)?;
    // The preview of a camera stands for a larger picture.
    let bucket = match key.stage {
        SurfaceStage::Thumb(stage) if stage != bucket => {
            let [width, height] = size.map(|side| side as f32);
            let factor = edge / width.max(height);
            return Some((key, [width * factor, height * factor]));
        }
        _ => bucket,
    };
    Some((key, shape(size, bucket, edge, scale)))
}

/// Of a cell in points, for a thumbnail with this size in texels.
fn shape(size: [u32; 2], bucket: ThumbBucket, edge: f32, scale: f32) -> [f32; 2] {
    let size = size.map(|side| side as f32);
    // A larger picture fills the cell. A smaller one keeps its size.
    let factor = if size[0].max(size[1]) >= bucket.edge() as f32 {
        edge.max(1.0)
    } else {
        1.0 / scale
    };
    size.map(|side| side * factor)
}

/// The tiny picture and the shape that the store has for an item, like [`thumb`].
fn hint(
    engine: &Engine,
    item: ItemId,
    edge: f32,
    scale: f32,
) -> Option<(Option<SurfaceKey>, [f32; 2])> {
    let bucket = bucket(edge);
    let hint = engine.thumb_hint(item, bucket)?;
    let size = [hint.size.width, hint.size.height];
    Some((hint.tiny, shape(size, bucket, edge, scale)))
}

/// Something to look at until [`thumb`] has the right one: the thumbnail of another cell size or
/// the tiny picture. The shape is there even when no picture is.
fn stand_in(
    engine: &Engine,
    textures: Option<&TexturePool>,
    item: ItemId,
    edge: f32,
    scale: f32,
) -> (Option<SurfaceKey>, Option<[f32; 2]>) {
    let wanted = bucket(edge);
    if engine.thumb(item, wanted) == ThumbState::Failed {
        return (None, None);
    }
    let is_there = |key: &SurfaceKey| textures.is_some_and(|t| t.thumb_size(key).is_some());
    let hint = hint(engine, item, edge, scale);
    let tiny = hint.and_then(|(tiny, _)| tiny);
    let other = |bucket| match engine.thumb(item, bucket) {
        ThumbState::Ready(key) if bucket != wanted => Some(key),
        _ => None,
    };
    let others = [ThumbBucket::Px640, ThumbBucket::Px320, ThumbBucket::Px160];
    let mut keys = others.into_iter().filter_map(other).chain(tiny);
    (keys.find(is_there), hint.map(|(_, shape)| shape))
}

/// Makes the grid fit the window and the set. The loop calls it in each frame and in every mode, so
/// that the grid is right before the viewer goes back to it. `size` is in physical pixels.
pub(crate) fn sync(window: &mut WindowState, engine: &Engine, size: [f32; 2], scale: f32) {
    external::tell(window);
    let is_empty = starts_empty(window);
    let since = *window.browser.empty.get_or_insert_with(Instant::now);
    let waits = is_empty && cfg!(target_os = "macos") && since.elapsed() < FILES_COME;
    window.places.waits.set(waits);
    if is_empty && !waits {
        window.mode = Mode::Browser;
        window.dirty = Dirty::all();
    }
    mark_place(window, engine);
    follow_server(window, engine);
    send_view(window, engine);
    usual::keep_last(window);
    if std::mem::take(&mut window.browser.arrived) {
        go_to::visited(window);
    }
    additions::sync(window, engine);
    let set = current(window, engine);
    let in_browser = window.mode == Mode::Browser;
    let browser = &mut window.browser;
    let [width, height] = size.map(|side| side / scale);
    let top = HEADER + filter::height(browser);
    let bottom = (height - STATUS - audio_bar::height(browser)).max(top + 1.0);
    let left = sidebar::width(width);
    let right = (width - preview::width(browser, width)).max(left + 1.0);
    browser.area = Some(egui::Rect::from_min_max(
        egui::pos2(left, top),
        egui::pos2(right, bottom),
    ));
    browser.is_narrow = sidebar::is_over(width);
    let trail = browser.folder().filter(|_| in_browser).map(places::trail);
    if let Some((name, _)) = trail.and_then(|trail| trail.into_iter().next())
        && window.viewer.title != name
    {
        window.viewer.title = name;
    }
    let Some(set) = set else { return };
    let layout = GridLayout {
        len: set.len(),
        edge: browser.edge(),
        width: right - left,
        height: bottom - top,
    };
    let index = window.focus.and_then(|item| set.index_of(item));
    if *browser.grid.layout() != layout {
        browser.grid.set_layout(layout, index);
        window.dirty |= Dirty::BROWSER;
    }
    let scroll = browser.grid.scroll();
    let height = f64::from(layout.height);
    browser.motion.step(Instant::now(), scroll, height);
    let seen = Some((set.id, set.rev));
    if browser.seen == seen {
        return;
    }
    browser.seen = seen;
    window.dirty |= Dirty::BROWSER;
    browser.grid.selection.retain(&*set);
    let Some(restore) = browser.restore.clone() else {
        return;
    };
    let mut focus = index;
    if focus.is_none()
        && let Some(name) = &restore.name
        && let Some(index) = (0..set.len()).find(|index| {
            let row = set.item_at(*index).and_then(|item| set.row(item));
            row.is_some_and(|row| row.name == *name)
        })
        && let Some(item) = set.item_at(index)
    {
        window.focus = Some(item);
        browser.grid.selection.only(item);
        focus = Some(index);
    }
    match (restore.scroll, focus) {
        (Some(scroll), _) => browser.grid.scroll_to(scroll),
        (None, Some(index)) => browser.grid.reveal(index),
        (None, None) => {}
    }
    browser.motion = Motion::default();
    if !matches!(set.state, ListState::Listing { .. }) {
        browser.restore = None;
    }
}

/// Shows the set in the window the way the user wants it.
fn send_view(window: &mut WindowState, engine: &Engine) {
    let browser = &window.browser;
    if browser.pending.is_some() || browser.view == browser.sent {
        return;
    }
    let Some(set) = current(window, engine) else {
        return;
    };
    let view = window.browser.view.clone();
    window.browser.sent.clone_from(&view);
    engine.send(EngineCommand::SetView { set: set.id, view });
    follow_focus(window);
}

/// The program was started without a file, so the window becomes a browser.
fn starts_empty(window: &WindowState) -> bool {
    let from = Origin::System;
    window.view == ViewId(0)
        && window.mode == Mode::Viewer { from }
        && window.set.is_none()
        && window.viewer.title.is_empty()
        && window.viewer.failed.is_none()
        && window.browser.pending.is_none()
}

/// Opens the first folder of a start without a file while the GPU still loads. Files from Finder can
/// come a moment later, so macOS waits for [`sync`].
pub(crate) fn begin(window: &mut WindowState, folder: &Path) -> Option<Command> {
    if cfg!(target_os = "macos") || !starts_empty(window) {
        return None;
    }
    window.mode = Mode::Browser;
    window.browser.begun = true;
    window.dirty = Dirty::all();
    Some(Command {
        arg: Some(folder.to_string_lossy().into()),
        ..Command::new("places.open")
    })
}

/// Takes from the set in the window how its server is doing.
fn mark_place(window: &mut WindowState, engine: &Engine) {
    let Some(set) = window.set.and_then(|set| engine.snapshot(set)) else {
        return;
    };
    let mark = Some((set.id, set.rev));
    if std::mem::replace(&mut window.browser.marked, mark) == mark {
        return;
    }
    let own = window.browser.folder.clone();
    let own = own.filter(|_| window.browser.set == window.set);
    let folder = own.or_else(|| {
        let location = set.store.location(set.item_at(0)?.slot)?;
        places::url_of(engine, &location)
    });
    let Some(folder) = folder.filter(|folder| remote_url(folder).is_some()) else {
        return;
    };
    let changed = match &set.state {
        ListState::Listing { .. } => false,
        ListState::Partial(error) if error.kind == VfsErrorKind::Cancelled => false,
        ListState::Partial(error) => {
            places::failed(&window.places, &folder, error);
            true
        }
        _ => places::connected(&folder),
    };
    if changed {
        window.dirty |= Dirty::CHROME | Dirty::BROWSER;
    }
}

/// Loads again what the window shows when its server is back.
fn follow_server(window: &mut WindowState, engine: &Engine) {
    let set = window.set.and_then(|set| engine.snapshot(set));
    let in_browser = window.mode == Mode::Browser;
    let trouble = window.browser.trouble.is_some() && in_browser;
    let folder = if trouble {
        window.browser.folder().map(Path::to_owned)
    } else {
        set.as_ref().and_then(|set| {
            let location = set.store.location(set.item_at(0)?.slot)?;
            places::url_of(engine, &location)
        })
    };
    let Some(folder) = folder.filter(|folder| remote_url(folder).is_some()) else {
        window.browser.returned = None;
        return;
    };
    let is_back = places::follow(engine, &folder, &mut window.browser.returned);
    if !is_back || window.browser.pending.is_some() {
        return;
    }
    if trouble {
        window.browser.asks_again = true;
    } else if let Some(set) = window.set {
        engine.send(EngineCommand::Refresh { set });
    }
    window.dirty |= Dirty::CHROME | Dirty::BROWSER | Dirty::MEDIA;
}

/// Keeps the item in focus on screen when the order changes.
pub(crate) fn follow_focus(window: &mut WindowState) {
    window.browser.restore = Some(Restore::default());
}

/// Larger or smaller cells. False at the end of the sizes.
pub(crate) fn resize(window: &mut WindowState, steps: isize, keep: Option<usize>) -> bool {
    let last = (EDGES.len() - 1) as isize;
    let browser = &mut window.browser;
    let old = browser.larger;
    let index = (EDGE as isize + old + steps).clamp(0, last);
    browser.larger = index - EDGE as isize;
    let layout = GridLayout {
        edge: browser.edge(),
        ..*browser.grid.layout()
    };
    browser.grid.set_layout(layout, keep);
    window.dirty |= Dirty::BROWSER;
    old != window.browser.larger
}

/// Takes in one event of the engine, for every window.
pub(crate) fn event(window: &mut WindowState, event: &Event, engine: &Engine) {
    files::event(window, event, engine);
    additions::event(window, event);
    if let Some(pending) = window.browser.failing.take() {
        let is_remote = remote_url(&pending.to.folder).is_some();
        match event {
            Event::OpenFailed { error, .. } if is_remote => {
                places::failed(&window.places, &pending.to.folder, error);
                // The page in place of the grid says it better.
                window.viewer.unsay();
                window.viewer.failed = None;
                window.browser.trouble = Some(Trouble {
                    pending,
                    error: Arc::clone(error),
                });
                window.dirty |= Dirty::CHROME | Dirty::BROWSER;
            }
            _ => places::gave_up(&pending.to.folder),
        }
    }
    let changed = match event {
        Event::SetChanged { set, .. }
        | Event::ThumbsReady { set, .. }
        | Event::DetailsReady { set, .. } => Some(*set),
        _ => None,
    };
    if window.mode == Mode::Browser && changed.is_some() && changed == window.browser.set {
        window.dirty |= Dirty::BROWSER;
    }
}

/// The thumbnails that the window wants. See `viewer::demand`.
pub(crate) fn demand(
    window: &WindowState,
    engine: &Engine,
    canvas: Size,
    scale: f32,
) -> Option<Demand> {
    if window.mode != Mode::Browser {
        return None;
    }
    let set = current(window, engine)?;
    let edge = window.browser.edge() * scale;
    let range = VisibleRange {
        set: set.id,
        set_rev: set.rev,
        items: window.browser.grid.visible(),
        bucket: bucket(edge),
    };
    Some(Demand {
        rev: 0,
        mode: DemandMode::Browser,
        focus: Default::default(),
        canvas,
        nav: window
            .browser
            .motion
            .nav(window.browser.grid.visible().len()),
        visible: [range].into_iter().collect(),
        media_playing: false,
    })
}

/// Runs inside a pass of egui, in the background layer. The grid keeps what was pressed and where
/// it is scrolled to, everything else goes through commands.
pub(crate) fn draw(
    ui: &mut egui::Ui,
    cx: &ScreenCx<'_>,
    browser: &mut BrowserState,
    focus: &mut Option<ItemId>,
    out: &mut ScreenOut,
) {
    if std::mem::take(&mut browser.asks_again) {
        out.commands.push(Command::new("places.retry"));
    }
    // Nothing of the window belongs to a picture.
    out.regions.canvas = Some(Rect::new(0.0, 0.0, 0.0, 0.0));
    let window = ui.ctx().content_rect();
    let set = shown(browser, cx.window, cx.engine);
    header::show(ui, cx, browser, window.width(), out);
    let Some(area) = browser.area else { return };
    let audio = audio_bar::height(browser);
    let end = egui::pos2(window.width(), area.bottom());
    let room = egui::Rect::from_min_max(egui::pos2(0.0, HEADER), end);
    sidebar::show(ui, cx, browser, room, out);
    let above = egui::pos2(area.left(), HEADER);
    let above = egui::Rect::from_min_max(above, egui::pos2(end.x, area.top()));
    filter::show(ui, cx, browser, above, set.as_deref(), out);
    let beside = egui::Rect::from_min_max(area.right_top(), end);
    preview::show(ui, cx, browser, beside, set.as_deref(), out);
    let bar = egui::Rect::from_min_max(egui::pos2(0.0, end.y + audio), window.max);
    let playing = egui::Rect::from_min_max(room.left_bottom(), bar.right_top());
    audio_bar::show(ui, cx, browser, playing, out);
    let failed = cx.window.viewer.failed.is_some();
    browser.begun |= set.is_some() || browser.target().is_some() || failed;
    if !browser.begun
        && cx.window.mode == Mode::Browser
        && let Some(first) = usual::first_folder(browser, cx.window)
    {
        browser.begun = true;
        out.commands.push(Command {
            arg: Some(first.to_string_lossy().into()),
            ..Command::new("places.open")
        });
    }

    match &set {
        _ if is_waiting(ui, cx, browser) => {
            let message = Message {
                title: t!("view-loading"),
                ..Message::default()
            };
            empty::in_middle(ui, area, &message);
        }
        Some(set) if set.len() > 0 && !browser.folder().is_some_and(places::is_removed) => {
            if !list::show(ui, cx, browser, area, set, focus, out) {
                grid(ui, cx, browser, area, set, focus, out);
            }
        }
        Some(set) if is_listing(set) => {}
        None if browser.pending.is_some() || browser.target().is_none() && !failed => {}
        set => {
            if set.is_some() {
                menu::show_on_page(ui, browser, area, out);
            }
            let (message, actions) = empty::message(browser, cx, set.as_deref());
            let pressed = empty::in_middle(ui, area, &message);
            out.commands
                .extend(pressed.and_then(|index| actions.get(index).cloned()));
        }
    }
    additions::show(ui, cx, browser, area, out);
    status::show(ui, cx, browser, set.as_deref(), *focus, bar, out);
    go_to::show(ui, cx, browser, out);
    // Behind a flight the viewer shows it.
    if cx.window.mode == Mode::Browser {
        files::show(ui, cx, out);
        places::show(ui, cx, out);
    }
}

fn is_listing(set: &SetSnapshot) -> bool {
    matches!(set.state, ListState::Listing { .. })
}

/// The set as cells.
fn grid(
    ui: &mut egui::Ui,
    cx: &ScreenCx<'_>,
    browser: &mut BrowserState,
    area: egui::Rect,
    set: &SetSnapshot,
    focus: &mut Option<ItemId>,
    out: &mut ScreenOut,
) {
    let edge = browser.edge();
    let scroll = browser.grid.scroll();
    let since = browser
        .opened_at
        .map(|at| cx.now.saturating_duration_since(at));
    let early = since.filter(|since| *since < ICON);
    let waits = Cell::new(false);
    let blank = Cell::new(false);
    let ready = RefCell::new((&mut browser.shapes, HashMap::new()));
    let look = |item| {
        let (shapes, keys) = &mut *ready.borrow_mut();
        let thumb = thumb(cx.engine, cx.textures, item, edge * cx.scale, cx.scale);
        let (key, shape) = match thumb {
            Some((key, shape)) => (Some(key), Some(shape)),
            None => {
                let bucket = bucket(edge * cx.scale);
                let is_ready = matches!(cx.engine.thumb(item, bucket), ThumbState::Ready(_));
                let found = stand_in(cx.engine, cx.textures, item, edge * cx.scale, cx.scale);
                let has_tiny = cx
                    .engine
                    .thumb_hint(item, bucket)
                    .is_some_and(|hint| hint.tiny.is_some());
                waits.set(waits.get() || is_ready || found.0.is_none() && has_tiny);
                found
            }
        };
        if let Some(shape) = shape {
            shapes.insert(item, shape);
        }
        if let Some(key) = key {
            keys.insert(item, key);
        }
        let shape = shapes.get(&item).copied();
        let mut look = cell::look(set, item, edge, cx.scale, shape);
        cell::finish(cx, set, item, edge, &mut look);
        match key {
            Some(_) => CellLook {
                fill: CellFill::Picture,
                ..look
            },
            None if early.is_some() && matches!(look.fill, CellFill::Plate(_)) => {
                blank.set(true);
                CellLook {
                    fill: CellFill::Blank,
                    ..look
                }
            }
            None => look,
        }
    };
    let shown = browser.grid.show(ui, area, set, focus, &look);
    let (_, keys) = ready.into_inner();
    browser.waits = waits.get();
    if let Some(early) = early.filter(|_| blank.get()) {
        ui.ctx().request_repaint_after(ICON - early);
    }
    out.grid = Some(physical(area, cx.scale));
    if shown.pressed.is_some() || scroll != browser.grid.scroll() {
        browser.moved();
    }
    if let Some(item) = shown.open.or(shown.aside) {
        *focus = Some(item);
        browser.clicked = shown.open.is_some();
        out.commands.push(Command {
            arg: shown.aside.map(|_| "aside".into()),
            ..Command::new("browse.open")
        });
    }
    if let Some(event) = shown.renamed {
        let how = match event {
            RenameEvent::Keep { next: false } => "keep",
            RenameEvent::Keep { next: true } => "next",
            RenameEvent::Drop => "drop",
        };
        out.commands.push(Command {
            arg: Some(how.into()),
            ..Command::new("files.rename_to")
        });
    }
    if let Some(response) = &shown.response {
        menu::show(ui, browser, response, out);
        drag::show(ui, cx, browser, response, shown.dragged, out);
    }
    if let Some((item, frame)) = shown.hovered {
        cell::hover(ui, cx, browser, set, item, frame);
        scrub::show(ui, cx, browser, item, frame, out);
    }
    if let Some((steps, at)) = shown.resize {
        let keep = browser.grid.index_at(area, at);
        out.resize = Some((steps, keep));
    }
    let cells = shown.cells.into_iter();
    out.regions.cells = cells
        .map(|(item, frame)| (item, physical(frame, cx.scale)))
        .collect();
    let fit = |item: &ItemId| match browser.shapes.get(item).filter(|_| cell::is_square()) {
        Some(shape) => ThumbFit::Crop(shape.map(|side| side.round() as u32)),
        // The cell has the shape of the picture, up to a pixel.
        None => ThumbFit::Cover,
    };
    let cells = out.regions.cells.iter();
    out.thumbs = cells
        .filter_map(|(item, rect)| Some((*keys.get(item)?, *rect, fit(item))))
        .collect();
}

/// A server takes longer than a disk, so the folder before does not stay on screen.
fn is_waiting(ui: &egui::Ui, cx: &ScreenCx<'_>, browser: &BrowserState) -> bool {
    let pending = browser.pending.as_ref();
    let Some(pending) = pending.filter(|pending| remote_url(&pending.to.folder).is_some()) else {
        return false;
    };
    let gone = cx.now.saturating_duration_since(pending.since);
    if gone < KEEP && browser.trouble.is_none() {
        ui.ctx().request_repaint_after(KEEP - gone);
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use fm_core::SortKey;

    use super::*;

    fn go(browser: &mut BrowserState, folder: &str, way: Way, set: u32) {
        let from = browser.folder.clone().map(|folder| Place {
            folder,
            restore: Restore::default(),
        });
        browser.pending = Some(Pending {
            to: Place {
                folder: folder.into(),
                restore: Restore::default(),
            },
            way,
            from,
            since: Instant::now(),
        });
        browser.opened(SetId(set));
    }

    #[test]
    fn the_history_goes_back_and_forward() {
        let mut window = WindowState::new(ViewId(0), Mode::Browser);
        let browser = &mut window.browser;
        go(browser, "a", Way::New, 1);
        assert!(!browser.can_go(Way::Back));
        go(browser, "b", Way::New, 2);
        // A folder that is opened once more is no new step.
        go(browser, "b", Way::New, 3);
        go(browser, "a", Way::Back, 4);
        assert!(!browser.can_go(Way::Back));
        assert_eq!(next(&window, Way::Forward), Some("b".into()));
        let browser = &mut window.browser;
        go(browser, "b", Way::Forward, 5);
        go(browser, "a", Way::Back, 6);
        go(browser, "c", Way::New, 7);
        assert!(!browser.can_go(Way::Forward));
        browser.failed();
        assert_eq!(browser.folder(), Some(Path::new("c")));
    }

    #[test]
    fn a_folder_that_does_not_open_can_be_left_or_tried_again() {
        let mut window = WindowState::new(ViewId(0), Mode::Browser);
        go(&mut window.browser, "a", Way::New, 1);
        let config = fm_engine::EngineConfig {
            canvas: Size::new(9, 9),
            cache_bytes: Some(1 << 20),
        };
        let engine = Engine::start(config, Arc::new(|| ()));
        let url = PathBuf::from("copyparty://nowhere/b/");
        let failed = Event::OpenFailed {
            op: fm_engine::OpId(1),
            error: Arc::new(VfsErrorKind::Offline.into()),
        };
        visit(&mut window, &engine, url.clone(), Way::New, None);
        window.browser.failed();
        event(&mut window, &failed, &engine);
        assert_eq!(window.browser.folder(), Some(&*url));
        assert_eq!(next(&window, Way::Again), Some(url.clone()));
        assert!(window.browser.can_go(Way::Back) && window.browser.leave_trouble());
        assert_eq!(window.browser.folder(), Some(Path::new("a")));

        visit(&mut window, &engine, url.clone(), Way::New, None);
        window.browser.failed();
        event(&mut window, &failed, &engine);
        visit(&mut window, &engine, url.clone(), Way::Again, None);
        window.browser.opened(SetId(2));
        assert_eq!(window.browser.folder(), Some(&*url));
        assert_eq!(next(&window, Way::Back), Some("a".into()));
    }

    #[test]
    fn esc_clears_the_selection_and_then_does_nothing() {
        let mut window = WindowState::new(ViewId(0), Mode::Browser);
        let item = ItemId {
            set: SetId(1),
            slot: 0,
        };
        window.browser.grid.selection.only(item);
        assert!(window.browser.dismiss());
        assert!(window.browser.grid.selection.is_empty());
        assert!(!window.browser.dismiss());
    }

    #[test]
    fn a_new_window_begins_like_the_last_one() {
        let mut window = WindowState::new(ViewId(0), Mode::Browser);
        resize(&mut window, 2, None);
        window.browser.view.sort.key = SortKey::Modified;
        window.browser.view.sort.folders_first = false;
        window.browser.view.hidden = true;
        window.browser.view.filter = "cat".into();
        keep_view(&window.browser);
        let mut later = WindowState::new(ViewId(1), Mode::Browser);
        usual::take(&mut later);
        assert_eq!(later.browser.edge(), 256.0);
        assert_eq!(later.browser.view.sort, window.browser.view.sort);
        assert!(later.browser.view.hidden && later.browser.view.filter.is_empty());
        // Only once, or a change of the settings would take back what the user has done here.
        resize(&mut later, -9, None);
        usual::take(&mut later);
        assert_eq!(later.browser.edge(), 96.0);
    }

    #[test]
    fn the_filter_stays_behind_with_its_folder() {
        let mut browser = BrowserState::default();
        go(&mut browser, "a", Way::New, 1);
        browser.view.filter = "cat".into();
        browser.view.hidden = true;
        assert_eq!(browser.opening_view(Path::new("a")).filter, "cat");
        let view = browser.opening_view(Path::new("b"));
        assert!(view.filter.is_empty() && view.hidden);
    }

    #[test]
    fn a_scroll_has_a_speed_and_a_jump_has_none() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut motion = Motion::default();
        motion.step(at(0), 0.0, 1000.0);
        motion.step(at(16), 9000.0, 1000.0);
        let nav = motion.nav(50);
        assert_eq!((nav.items_per_second, nav.held), (0.0, false));
        assert_eq!(motion.rests_at(), Some(at(96)));
        motion.step(at(96), 9000.0, 1000.0);
        assert_eq!(motion.rests_at(), None);
        // Up by three screens in a second.
        for step in 0..30 {
            motion.step(at(100 + 10 * step), 9000.0 - 30.0 * step as f64, 1000.0);
        }
        let nav = motion.nav(50);
        assert_eq!((nav.items_per_second, nav.held), (150.0, false));
        assert_eq!(nav.direction, Direction::Backward);
        for step in 0..30 {
            motion.step(at(400 + 10 * step), 8130.0 + 90.0 * step as f64, 1000.0);
        }
        assert!(motion.nav(50).held);
    }

    #[test]
    fn the_sizes_stop_at_the_ends() {
        let mut window = WindowState::new(ViewId(0), Mode::Browser);
        assert_eq!(window.browser.edge(), 160.0);
        assert!(resize(&mut window, 9, None));
        assert_eq!(window.browser.edge(), 320.0);
        assert!(!resize(&mut window, 1, None));
        assert!(resize(&mut window, -9, None));
        assert_eq!(window.browser.edge(), 96.0);
    }
}
