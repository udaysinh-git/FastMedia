//! The grid of thumbnails: which cells are on screen, what the pointer and the keys do in it, and
//! the names and outlines around the pictures. It never looks at an item that is off screen.

mod caption;
mod find;
mod hover;
mod layout;
mod marks;
mod rename;
mod scroll;
mod selection;
mod wheel;

use fm_core::tune;
use std::ops::Range;

use egui::{
    Color32, PointerButton, Pos2, Rect, Response, Role, Sense, Stroke, StrokeKind, Ui, WidgetInfo,
    pos2, vec2,
};
use fm_core::{GridSource, ItemId, MediaKind};

use crate::theme::{Icon, RING, TextStyle, Theme, icon, radius, size};

pub use hover::HoverCard;
pub use layout::{GridLayout, Move};
pub use marks::Marks;
pub use rename::{Rename, RenameEvent};
pub use selection::Selection;

use caption::Caption;

/// Sides of the picture square that the user can choose from.
pub const EDGES: [f32; 6] = [96.0, 128.0, 160.0, 208.0, 256.0, 320.0];
/// Between the frame and its outline.
const OUTLINE_GAP: f32 = 3.0;
/// How much of a dimmed picture is covered.
const DIM: f32 = 0.5;
/// Points per second for each point that a selection rectangle is dragged over the edge.
const EDGE_SPEED: f32 = 10.0;

/// What the grid remembers between two frames.
#[derive(Clone, Debug, Default)]
pub struct GridState {
    layout: GridLayout,
    /// In points from the top of the contents.
    scroll: f64,
    pub selection: Selection,
    /// Its place stays empty, because the picture is on its way or open in the viewer.
    pub hidden: Option<ItemId>,
    band: Option<Band>,
    typed: find::Typed,
    /// The part of a notch with Ctrl that has not changed the size of the cells yet.
    turned: f32,
    /// The name of this item is a field.
    pub rename: Option<Rename>,
}

/// A selection rectangle that is being drawn.
#[derive(Clone, Debug)]
struct Band {
    from: (f32, f64),
    to: (f32, f64),
    /// What was chosen before.
    base: Selection,
}

/// How a cell looks.
#[derive(Clone, Debug, PartialEq)]
pub struct CellLook {
    /// Of the picture in points. Larger ones are made to fit, smaller ones stay as they are.
    pub size: [f32; 2],
    pub fill: CellFill,
    /// The second line of large cells.
    pub detail: Option<String>,
    /// At the right of the name after a sign for playing: the length of a film.
    pub length: Option<String>,
    /// At the right of the name when there is no length: `PDF`, `RAW`.
    pub badge: Option<String>,
    /// A small sign for a damaged file or one that is only in the cloud.
    pub sign: Option<Icon>,
    /// Half as strong, for files that are cut or rejected.
    pub dim: bool,
    pub marks: Marks,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CellFill {
    /// The picture is drawn by somebody else below the grid.
    Picture,
    /// A plate for a picture that is about to come.
    Blank,
    /// A plate with an icon until the picture is there.
    Plate(Icon),
    /// Only an icon.
    Icon(Icon),
}

/// What the user did in a pass, and what the pass has drawn.
#[derive(Clone, Debug, Default)]
pub struct GridOut {
    /// Double click.
    pub open: Option<ItemId>,
    /// Middle click.
    pub aside: Option<ItemId>,
    /// A drag has begun on this one, and with it on all that are chosen.
    pub dragged: Option<ItemId>,
    /// The pointer is over this one, with the place of its picture.
    pub hovered: Option<(ItemId, Rect)>,
    /// The user is done with the field of [`GridState::rename`].
    pub renamed: Option<RenameEvent>,
    /// The whole grid, for its context menu. A right click has chosen the item under the pointer
    /// before, or nothing beside the items.
    pub response: Option<Response>,
    /// The button went down on this one.
    pub pressed: Option<ItemId>,
    /// Steps of `Ctrl` with the wheel, positive for larger cells, and where the pointer was.
    pub resize: Option<(i32, Pos2)>,
    /// The visible cells with the places of their pictures in points of the window. The hidden one
    /// is missing.
    pub cells: Vec<(ItemId, Rect)>,
}

/// Without the extension when the settings say so.
fn shown_name(name: &str, kind: MediaKind) -> &str {
    if tune::EXTENSIONS.is_on() || kind == MediaKind::Folder {
        return name;
    }
    match name.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem,
        _ => name,
    }
}

impl GridState {
    pub fn layout(&self) -> &GridLayout {
        &self.layout
    }

    pub fn scroll(&self) -> f64 {
        self.scroll
    }

    pub fn scroll_to(&mut self, scroll: f64) {
        self.scroll = scroll.clamp(0.0, self.layout.max_scroll());
    }

    /// Forgets everything that belongs to one folder.
    pub fn reset(&mut self) {
        *self = Self {
            layout: GridLayout {
                len: 0,
                ..self.layout
            },
            ..Self::default()
        };
    }

    /// Indices of the cells on screen.
    pub fn visible(&self) -> Range<usize> {
        self.layout.visible(self.scroll)
    }

    /// Takes over a new size, a new count or another cell size, before the pass that shows it.
    /// When the columns change, the cell `keep` stays at its height on the screen, or else the
    /// first visible one.
    pub fn set_layout(&mut self, layout: GridLayout, keep: Option<usize>) {
        let old = std::mem::replace(&mut self.layout, layout);
        let same_cells = old.edge == layout.edge && old.columns() == layout.columns();
        if old.len > 0 && !same_cells {
            let visible = old.visible(self.scroll);
            let keep = keep.filter(|index| visible.contains(index));
            // At the top the list stays at its top.
            if let Some(index) = keep.or((self.scroll > 0.0).then_some(visible.start)) {
                let on_screen = old.corner(index).1 - self.scroll;
                self.scroll = layout.corner(index).1 - on_screen;
            }
        }
        self.scroll_to(self.scroll);
    }

    /// Scrolls only as far as needed to show all of a cell.
    pub fn reveal(&mut self, index: usize) {
        self.scroll = self.layout.reveal(index, self.scroll);
    }

    /// The cell at a point of the window. `area` is the one that [`GridState::show`] gets.
    pub fn index_at(&self, area: Rect, at: Pos2) -> Option<usize> {
        let (x, y) = self.inside(area, at);
        self.layout.index_at(x, y)
    }

    fn inside(&self, area: Rect, at: Pos2) -> (f32, f64) {
        (
            at.x - area.left(),
            f64::from(at.y - area.top()) + self.scroll,
        )
    }

    /// The place of a picture in points of the window, also for a cell that is off screen. `scale`
    /// is the count of physical pixels per point, on which the frame begins and ends.
    pub fn frame(&self, area: Rect, index: usize, size: [f32; 2], scale: f32) -> Rect {
        let edge = self.layout.edge;
        let [width, height] = size.map(|side| side.max(1.0));
        let fit = (edge / width).min(edge / height).min(1.0);
        let round = |value: f32| (value * scale).round() / scale;
        let (width, height) = (round(width * fit).max(1.0), round(height * fit).max(1.0));
        let (x, y) = self.layout.corner(index);
        let left = round(area.left() + x + (edge - width) / 2.0);
        let bottom = round(area.top() + (y - self.scroll) as f32 + edge);
        Rect::from_min_size(pos2(left, bottom - height), vec2(width, height))
    }

    /// Moves the focus by a key. `extend` chooses all cells on the way.
    pub fn go(
        &mut self,
        source: &dyn GridSource,
        focus: &mut Option<ItemId>,
        to: Move,
        extend: bool,
    ) {
        let at = focus.and_then(|item| source.index_of(item));
        let next = match at {
            Some(at) => self.layout.go(at, to),
            // The first key only shows where the focus is.
            None if to == Move::Last => source.len().saturating_sub(1),
            None if to == Move::First => 0,
            None => self.visible().start,
        };
        let Some(item) = source.item_at(next) else {
            return;
        };
        if extend {
            self.selection.extend_to(source, next);
        } else {
            self.selection.only(item);
        }
        *focus = Some(item);
        self.reveal(next);
    }

    /// Draws the visible cells and takes the input of the pointer and typed letters. `area` has the
    /// size of the layout.
    pub fn show(
        &mut self,
        ui: &Ui,
        area: Rect,
        source: &dyn GridSource,
        focus: &mut Option<ItemId>,
        look: &dyn Fn(ItemId) -> CellLook,
    ) -> GridOut {
        let mut out = GridOut::default();
        let id = ui.scope_id().with("grid");
        // Not focusable: the arrows move in it all the time.
        let response = ui.interact(area, id, Sense::CLICK | Sense::DRAG);
        let bar = Rect::from_min_max(pos2(area.right() - scroll::ROOM, area.top()), area.max);
        let bar = ui.interact(bar, id.with("bar"), Sense::DRAG);
        self.wheel(ui, area, &mut out);
        self.type_name(ui, source, focus);

        let scale = ui.ctx().pixels_per_point();
        let hit = |grid: &Self, at: Pos2| {
            let index = grid.index_at(area, at)?;
            let item = source.item_at(index)?;
            let frame = grid.frame(area, index, look(item).size, scale);
            let (left, top) = grid.layout.corner(index);
            let text = area.top() + (top - grid.scroll) as f32 + grid.layout.edge;
            let on_text = at.y >= text && at.x >= area.left() + left;
            (on_text || frame.expand(OUTLINE_GAP).contains(at)).then_some((index, item))
        };
        let pointer = ui.input(|input| input.pointer.interact_pos());
        let over = pointer.filter(|_| response.contains_pointer() && !bar.contains_pointer());
        let under = over.and_then(|at| hit(self, at));
        self.pointer(
            ui, area, &response, pointer, over, under, source, focus, &mut out,
        );
        self.scroll_bar(ui, area, &bar);
        self.cells(
            ui,
            area,
            source,
            *focus,
            under.map(|(_, item)| item),
            look,
            &mut out,
        );
        out.response = Some(response);
        out
    }

    #[expect(clippy::too_many_arguments, reason = "one step of `show`")]
    fn pointer(
        &mut self,
        ui: &Ui,
        area: Rect,
        response: &egui::Response,
        pointer: Option<Pos2>,
        over: Option<Pos2>,
        under: Option<(usize, ItemId)>,
        source: &dyn GridSource,
        focus: &mut Option<ItemId>,
        out: &mut GridOut,
    ) {
        let (pressed, down, modifiers, dt) = ui.input(|input| {
            let pointer = &input.pointer;
            (
                pointer.primary_pressed(),
                pointer.primary_down(),
                input.modifiers,
                input.stable_dt.min(0.1),
            )
        });
        let (add, extend) = (modifiers.command, modifiers.shift);
        if let Some(at) = over.filter(|_| pressed) {
            match under {
                Some((index, item)) => {
                    if extend {
                        self.selection.extend_to(source, index);
                    } else if add {
                        self.selection.toggle(item);
                    } else if !self.selection.contains(item) {
                        self.selection.only(item);
                    }
                    *focus = Some(item);
                    out.pressed = Some(item);
                }
                None => {
                    if !add && !extend {
                        self.selection.clear();
                    }
                    let at = self.inside(area, at);
                    self.band = Some(Band {
                        from: at,
                        to: at,
                        base: self.selection.clone(),
                    });
                }
            }
        } else if response.clicked()
            && !add
            && !extend
            && let Some((_, item)) = under
        {
            // Until here all chosen ones could have been dragged.
            self.selection.only(item);
        }
        let single = tune::OPEN_WITH.choice() == 1 && response.clicked() && !add && !extend;
        if single || response.double_clicked() {
            out.open = under.map(|(_, item)| item);
        } else if response.clicked_by(PointerButton::Middle) {
            out.aside = under.map(|(_, item)| item);
        } else if response.secondary_clicked() {
            match under {
                Some((_, item)) => {
                    if !self.selection.contains(item) {
                        self.selection.only(item);
                    }
                    *focus = Some(item);
                }
                None => self.selection.clear(),
            }
        }
        if response.drag_started_by(PointerButton::Primary) && self.band.is_none() {
            out.dragged = (*focus).filter(|item| self.selection.contains(*item));
        }
        if !down {
            self.band = None;
        }
        if let (Some(mut band), Some(at)) = (self.band.take(), pointer) {
            let outside = (at.y - area.bottom()).max(0.0) + (at.y - area.top()).min(0.0);
            if outside != 0.0 {
                self.scroll_to(self.scroll + f64::from(outside * EDGE_SPEED * dt));
                ui.ctx().request_repaint();
            }
            let to = self.inside(area, at);
            if to != band.to {
                band.to = to;
                self.selection.clone_from(&band.base);
                for index in self.layout.touched(band.from, band.to) {
                    if let Some(item) = source.item_at(index) {
                        self.selection.add(item);
                    }
                }
            }
            self.band = Some(band);
        }
    }

    #[expect(clippy::too_many_arguments, reason = "one step of `show`")]
    fn cells(
        &mut self,
        ui: &Ui,
        area: Rect,
        source: &dyn GridSource,
        focus: Option<ItemId>,
        under: Option<ItemId>,
        look: &dyn Fn(ItemId) -> CellLook,
        out: &mut GridOut,
    ) {
        let theme = Theme::of(ui.ctx());
        let color = &theme.color;
        let painter = ui.painter().with_clip_rect(area);
        let scale = ui.ctx().pixels_per_point();
        let edge = self.layout.edge;
        let mut field = None;
        for index in self.visible() {
            let Some(item) = source.item_at(index) else {
                continue;
            };
            let Some(row) = source.row(item) else {
                continue;
            };
            let look = look(item);
            let frame = self.frame(area, index, look.size, scale);
            let (left, top) = self.layout.corner(index);
            let corner = pos2(area.left() + left, area.top() + (top - self.scroll) as f32);
            let selected = self.selection.contains(item);
            if self.hidden != Some(item) {
                match look.fill {
                    CellFill::Picture => {}
                    CellFill::Blank => {
                        painter.rect_filled(frame, radius::MEDIA, color.panel);
                    }
                    CellFill::Plate(icon) => {
                        painter.rect_filled(frame, radius::MEDIA, color.panel);
                        icon.paint(&painter, frame.center(), size::ICON_STATE, color.text_muted);
                    }
                    CellFill::Icon(icon) => {
                        let side = frame.width().min(frame.height());
                        icon.paint(&painter, frame.center(), side, color.text_secondary);
                    }
                }
                if look.dim {
                    let veil = color.window.gamma_multiply(DIM);
                    painter.rect_filled(frame, radius::MEDIA, veil);
                }
                marks::paint(&painter, &theme, frame, &look.marks);
                let outline = |width: f32, color: Color32| {
                    painter.rect_stroke(
                        frame.expand(OUTLINE_GAP),
                        radius::MEDIA,
                        Stroke::new(width, color),
                        StrokeKind::Outside,
                    );
                };
                if selected {
                    outline(RING, color.accent);
                } else if focus == Some(item) {
                    outline(theme.line_width(), color.line_strong);
                }
                out.cells.push((item, frame));
                if under == Some(item) {
                    out.hovered = Some((item, frame));
                }
            }

            let caption = Rect::from_min_size(
                pos2(corner.x, corner.y + edge + layout::CAPTION_GAP),
                vec2(edge, TextStyle::Small.line_height()),
            );
            let renamed = self.rename.as_ref().filter(|rename| rename.item == item);
            if renamed.is_some() {
                field = Some(caption);
            } else if tune::CELL_NAMES.is_on() {
                Caption {
                    name: shown_name(row.name, row.kind),
                    look: &look,
                    selected,
                    hovered: under == Some(item),
                    two_lines: self.layout.has_two_lines(),
                }
                .paint(&painter, &theme, caption);
            }

            let size = vec2(edge, self.layout.cell_height());
            let cell = Rect::from_min_size(corner, size).intersect(area);
            let id = ui.scope_id().with(("cell", item));
            let response = ui.interact(cell, id, Sense::hover());
            response.widget_info(|| WidgetInfo::selected(Role::ListItem, true, selected, row.name));
        }
        if let Some(band) = &self.band
            && band.from != band.to
        {
            let place =
                |(x, y): (f32, f64)| pos2(area.left() + x, area.top() + (y - self.scroll) as f32);
            let rect = Rect::from_two_pos(place(band.from), place(band.to));
            let line = Stroke::new(theme.line_width(), color.accent);
            painter.rect_stroke(rect, radius::MEDIA, line, StrokeKind::Inside);
        }
        if let (Some(rename), Some(place)) = (&mut self.rename, field) {
            out.renamed = rename.show(ui, area, place);
        }
    }
}

/// The icon of a kind of file.
pub fn kind_icon(kind: fm_core::MediaKind) -> Icon {
    use fm_core::MediaKind;
    match kind {
        MediaKind::Image => icon::IMAGE,
        MediaKind::Video => icon::FILM_STRIP,
        MediaKind::Audio => icon::MUSIC_NOTE,
        MediaKind::Model | MediaKind::Splat => icon::CUBE,
        MediaKind::Folder => icon::FOLDER,
        MediaKind::Archive | MediaKind::Document | MediaKind::Other => icon::FILE,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable as _;
    use fm_core::{ItemDetails, MediaKind, Row, SetId};

    use super::*;
    use crate::theme::install_bundled_fonts;

    struct Names(Vec<String>);

    impl GridSource for Names {
        fn rev(&self) -> u64 {
            1
        }

        fn len(&self) -> usize {
            self.0.len()
        }

        fn item_at(&self, index: usize) -> Option<ItemId> {
            let set = SetId(1);
            (index < self.0.len()).then_some(ItemId {
                set,
                slot: index as u32,
            })
        }

        fn index_of(&self, item: ItemId) -> Option<usize> {
            Some(item.slot as usize).filter(|index| *index < self.0.len())
        }

        fn row(&self, item: ItemId) -> Option<Row<'_>> {
            let name = self.0.get(item.slot as usize)?;
            Some(Row {
                name,
                kind: MediaKind::Image,
                size: None,
                mtime_ns: None,
                flags: Default::default(),
            })
        }

        fn details(&self, _: ItemId) -> Option<Arc<ItemDetails>> {
            None
        }
    }

    #[derive(Default)]
    struct Page {
        grid: GridState,
        focus: Option<ItemId>,
        opened: Option<u32>,
        drawn: usize,
    }

    #[test]
    fn the_pointer_and_the_letters_choose_items() {
        let names = (0..100_000).map(|index| format!("p{index}.jpg")).collect();
        let source = Names(names);
        let show = move |ui: &mut Ui, page: &mut Page| {
            let area = ui.max_rect();
            let layout = GridLayout {
                len: source.len(),
                edge: 96.0,
                width: area.width(),
                height: area.height(),
            };
            page.grid.set_layout(layout, None);
            let look = |_| CellLook {
                size: [3000.0, 2000.0],
                fill: CellFill::Plate(icon::IMAGE),
                length: None,
                detail: None,
                badge: None,
                sign: None,
                dim: false,
                marks: Marks::default(),
            };
            let out = page.grid.show(ui, area, &source, &mut page.focus, &look);
            page.opened = page.opened.or(out.open.map(|item| item.slot));
            page.drawn = out.cells.len();
        };
        let mut harness = Harness::builder()
            .with_size([700.0, 400.0])
            .with_context_setup(|ctx| {
                install_bundled_fonts(ctx);
                Theme::default().apply(ctx);
            })
            .build_ui_state(show, Page::default());
        let chosen = |harness: &Harness<'_, Page>| {
            let items = harness.state().grid.selection.items();
            items.map(|item| item.slot).collect::<Vec<_>>()
        };
        assert!(harness.state().drawn < 60, "{}", harness.state().drawn);
        harness.get_by_label("p1.jpg").click();
        harness.run();
        assert_eq!(chosen(&harness), [1]);
        harness
            .get_by_label("p3.jpg")
            .click_modifiers(egui::Modifiers::SHIFT);
        harness.run();
        assert_eq!(chosen(&harness), [1, 2, 3]);
        harness
            .get_by_label("p2.jpg")
            .click_modifiers(egui::Modifiers::COMMAND);
        harness.run();
        assert_eq!(chosen(&harness), [1, 3]);
        assert_eq!(harness.state().opened, None);
        harness.get_by_label("p3.jpg").click_secondary();
        harness.run();
        assert_eq!(chosen(&harness), [1, 3]);
        harness.get_by_label("p4.jpg").click_secondary();
        harness.run();
        assert_eq!(chosen(&harness), [4]);
        harness.event(egui::Event::Text("p99999".into()));
        harness.run();
        assert_eq!(chosen(&harness), [99_999]);
        assert!(harness.state().grid.scroll() > 1_000_000.0);
    }
}
