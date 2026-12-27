//! The browser: a folder as a grid with a header and a status bar.
//!
//! The border to the flight between a cell and the viewer is two functions, [`open_item`] and
//! [`return_to_grid`]. Both change the mode at once and know the place of the cell in the window.

mod header;
pub(crate) mod morph;
mod status;

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use fm_core::{
    Demand, DemandMode, GridSource as _, ItemId, ListState, MediaKind, SetId, SetSnapshot, Size,
    SurfaceKey, ThumbBucket, VfsErrorKind, VisibleRange,
};
use fm_engine::{Engine, Event, FolderView, ThumbState};
use fm_gpu::{Rect, TexturePool};
use fm_ui::grid::{CellFill, CellLook, EDGES, GridLayout, GridState, Selection, kind_icon};
use fm_ui::t;
use fm_ui::theme::{icon, size};
use fm_ui::widgets::Message;

use crate::commands::Command;
use crate::redraw::Dirty;
use crate::screen::{ScreenCx, ScreenOut};
use crate::state::{Mode, Origin, WindowState};

pub(crate) use header::KEYS;

/// Points.
const HEADER: f32 = 40.0;
const STATUS: f32 = 24.0;
/// Index into [`EDGES`] of a new window.
const EDGE: usize = 2;
/// Of the icon that stands for a folder.
const FOLDER: f32 = size::ICON_STATE * 2.0;

/// The part of [`WindowState`] that only the browser changes.
#[derive(Default)]
pub struct BrowserState {
    pub(crate) grid: GridState,
    /// The set that shows `folder`. Another one in the window belongs to files from the system.
    set: Option<SetId>,
    folder: Option<PathBuf>,
    pub(crate) view: FolderView,
    /// Steps away from the usual cell size.
    larger: isize,
    back: Vec<Place>,
    forward: Vec<Place>,
    /// On its way. The old folder stays until the new one is there.
    pending: Option<Pending>,
    /// What the listing still has to find.
    restore: Option<Restore>,
    /// The revision of the set in the last frame.
    seen: Option<(SetId, u64)>,
    /// Of the grid, in points of the window.
    area: Option<egui::Rect>,
    /// Of the pictures whose thumbnail was there once, in points.
    shapes: HashMap<ItemId, [f32; 2]>,
    sum: Sum,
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

struct Pending {
    to: Place,
    way: Way,
    /// Where the window was.
    from: Option<Place>,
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
        self.folder.as_deref()
    }

    pub(crate) fn can_go(&self, way: Way) -> bool {
        match way {
            Way::Back => !self.back.is_empty(),
            Way::Forward => !self.forward.is_empty(),
            Way::New | Way::Again => self.folder.is_some(),
        }
    }

    /// The set was listed for [`visit`].
    pub(crate) fn opened(&mut self, set: SetId) {
        let Some(Pending { to, way, from }) = self.pending.take() else {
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
        self.restore = Some(to.restore);
        self.seen = None;
        self.shapes.clear();
        self.grid.reset();
    }

    pub(crate) fn failed(&mut self) {
        self.pending = None;
    }

    /// The user has moved, so the place from before does not count any more.
    pub(crate) fn moved(&mut self) {
        self.restore = None;
    }

    /// Nothing is on its way.
    pub(crate) fn is_settled(&self) -> bool {
        self.pending.is_none() && self.restore.is_none() && self.set.is_some()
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
    let browser = &mut window.browser;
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
    });
}

/// The folder that the history has next.
pub(crate) fn next(window: &WindowState, way: Way) -> Option<PathBuf> {
    let browser = &window.browser;
    match way {
        Way::Back => browser.back.last().map(|place| place.folder.clone()),
        Way::Forward => browser.forward.last().map(|place| place.folder.clone()),
        Way::New | Way::Again => browser.folder.clone(),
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
    window.flights.open(item, from);
    window.mode = Mode::Viewer {
        from: Origin::Browser,
    };
    window.focus = Some(item);
    window.browser.moved();
    window.viewer.opened();
    window.viewer.forget_picture();
    window.dirty = Dirty::all();
}

/// Leaves the viewer for the grid, with the item that was seen last in view. Returns where its
/// picture lies in the grid, in physical pixels of the window: the end of the flight.
pub fn return_to_grid(window: &mut WindowState, engine: &Engine, scale: f32) -> Option<Rect> {
    window.mode = Mode::Browser;
    window.dirty = Dirty::all();
    let set = current(window, engine)?;
    let item = window.focus?;
    let index = set.index_of(item)?;
    window.flights.close(item);
    let grid = &mut window.browser.grid;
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
    let shape = browser.shapes.get(&item).copied();
    let size = look(&set, item, browser.edge(), scale, shape).size;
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
        ..=128.0 => ThumbBucket::Px128,
        ..=256.0 => ThumbBucket::Px256,
        ..=512.0 => ThumbBucket::Px512,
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
    let size = textures?.thumb_size(&key)?.map(|side| side as f32);
    // A larger picture fills the cell. A smaller one keeps its size.
    let factor = if size[0].max(size[1]) >= bucket.edge() as f32 {
        edge.max(1.0)
    } else {
        1.0 / scale
    };
    Some((key, size.map(|side| side * factor)))
}

/// How a cell looks before its thumbnail is there: a plate with the shape of the picture.
fn look(
    set: &SetSnapshot,
    item: ItemId,
    edge: f32,
    scale: f32,
    shape: Option<[f32; 2]>,
) -> CellLook {
    let row = set.row(item);
    let kind = row.map_or(MediaKind::Other, |row| row.kind);
    let details = set.details(item);
    let dimensions = details.and_then(|details| details.dimensions);
    let icon = kind_icon(kind);
    let size = match (dimensions, kind) {
        (_, MediaKind::Folder) => [FOLDER; 2],
        _ if let Some(shape) = shape => shape,
        (Some(size), _) => [size.width, size.height].map(|side| side as f32 / scale),
        (None, MediaKind::Image) => [edge, edge * 2.0 / 3.0],
        (None, MediaKind::Video) => [edge, edge * 9.0 / 16.0],
        _ => [edge; 2],
    };
    let bytes = row
        .and_then(|row| row.size)
        .filter(|_| kind != MediaKind::Folder);
    CellLook {
        size,
        fill: if kind == MediaKind::Folder {
            CellFill::Icon(icon)
        } else {
            CellFill::Plate(icon)
        },
        detail: match dimensions {
            Some(size) => Some(fm_ui::text::dimensions(size.width, size.height)),
            None => bytes.map(fm_ui::text::file_size),
        },
    }
}

/// Makes the grid fit the window and the set. The loop calls it in each frame and in every mode, so
/// that the grid is right before the viewer goes back to it. `size` is in physical pixels.
pub(crate) fn sync(window: &mut WindowState, engine: &Engine, size: [f32; 2], scale: f32) {
    let set = current(window, engine);
    let in_browser = window.mode == Mode::Browser;
    let browser = &mut window.browser;
    let [width, height] = size.map(|side| side / scale);
    let bottom = (height - STATUS).max(HEADER + 1.0);
    browser.area = Some(egui::Rect::from_min_max(
        egui::pos2(0.0, HEADER),
        egui::pos2(width, bottom),
    ));
    if let Some(folder) = browser.folder.as_deref().filter(|_| in_browser) {
        let name = folder.file_name().unwrap_or(folder.as_os_str());
        let name = name.to_string_lossy();
        if window.viewer.title != name {
            window.viewer.title = name.into_owned();
        }
    }
    let Some(set) = set else { return };
    let layout = GridLayout {
        len: set.len(),
        edge: browser.edge(),
        width,
        height: bottom - HEADER,
    };
    let index = window.focus.and_then(|item| set.index_of(item));
    if *browser.grid.layout() != layout {
        browser.grid.set_layout(layout, index);
        window.dirty |= Dirty::BROWSER;
    }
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
    if !matches!(set.state, ListState::Listing { .. }) {
        browser.restore = None;
    }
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
pub(crate) fn event(window: &mut WindowState, event: &Event) {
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
        nav: Default::default(),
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
    // Nothing of the window belongs to a picture.
    out.regions.canvas = Some(Rect::new(0.0, 0.0, 0.0, 0.0));
    let window = ui.ctx().content_rect();
    let set = shown(browser, cx.window, cx.engine);
    header::show(ui, cx, browser, window.width(), out);
    let Some(area) = browser.area else { return };
    let bar = egui::Rect::from_min_max(area.left_bottom(), window.max);

    let is_listing = |set: &SetSnapshot| matches!(set.state, ListState::Listing { .. });
    match &set {
        Some(set) if set.len() > 0 => {
            let edge = browser.edge();
            let scroll = browser.grid.scroll();
            let ready = RefCell::new((&mut browser.shapes, HashMap::new()));
            let look = |item| {
                let (shapes, keys) = &mut *ready.borrow_mut();
                let thumb = thumb(cx.engine, cx.textures, item, edge * cx.scale, cx.scale);
                if let Some((key, shape)) = thumb {
                    shapes.insert(item, shape);
                    keys.insert(item, key);
                }
                let shape = shapes.get(&item).copied();
                let look = look(set, item, edge, cx.scale, shape);
                match thumb {
                    Some(_) => CellLook {
                        fill: CellFill::Picture,
                        ..look
                    },
                    None => look,
                }
            };
            let shown = browser.grid.show(ui, area, &**set, focus, &look);
            let (_, keys) = ready.into_inner();
            out.grid = Some(physical(area, cx.scale));
            if shown.pressed.is_some() || scroll != browser.grid.scroll() {
                browser.moved();
            }
            if shown.open.is_some() {
                *focus = shown.open;
                out.commands.push(Command::new("browse.open"));
            }
            if let Some((steps, at)) = shown.resize {
                let keep = browser.grid.index_at(area, at);
                out.resize = Some((steps, keep));
            }
            let cells = shown.cells.into_iter();
            out.regions.cells = cells
                .map(|(item, frame)| (item, physical(frame, cx.scale)))
                .collect();
            let cells = out.regions.cells.iter();
            out.thumbs = cells
                .filter_map(|(item, rect)| Some((*keys.get(item)?, *rect)))
                .collect();
        }
        Some(set) if is_listing(set) => {}
        None if browser.pending.is_some() => {}
        set => {
            let (message, reload) = message(browser, cx, set.as_deref());
            let builder = egui::UiBuilder::new().max_rect(area).id_salt("message");
            let pressed = ui.scope_builder(builder, |ui| message.show(ui)).inner;
            if pressed.is_some() && reload {
                out.commands.push(Command::new("browse.reload"));
            }
        }
    }
    status::show(ui, cx, browser, set.as_deref(), *focus, bar);
}

/// What stands in place of the grid, and whether its button reloads the folder.
fn message(
    browser: &BrowserState,
    cx: &ScreenCx<'_>,
    set: Option<&SetSnapshot>,
) -> (Message, bool) {
    let mut message = Message {
        icon: Some(icon::FOLDER),
        ..Message::default()
    };
    let Some(set) = set else {
        message.title = match &cx.window.viewer.failed {
            Some(text) => text.clone(),
            None => t!("browse-no-folder"),
        };
        return (message, false);
    };
    let ListState::Partial(error) = &set.state else {
        message.title = t!("view-empty");
        return (message, false);
    };
    let name = browser.folder.as_deref().map(|folder| {
        let name = folder.file_name().unwrap_or(folder.as_os_str());
        name.to_string_lossy().into_owned()
    });
    let name = name.unwrap_or_default();
    if error.kind == VfsErrorKind::PermissionDenied {
        message.icon = Some(icon::LOCK);
        message.title = t!("view-no-permission", name = name);
    } else {
        message.icon = Some(icon::WARNING);
        message.title = t!("view-unreadable", name = name);
        message.detail = Some(error.to_string());
    }
    message.actions = vec![t!("view-try-again")];
    (message, true)
}

#[cfg(test)]
mod tests {
    use fm_core::ViewId;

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
