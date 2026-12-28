//! The grid of thumbnails: which cells are on screen, what the pointer and the keys do in it, and
//! the names and outlines around the pictures. It never looks at an item that is off screen.

mod layout;
mod selection;

use std::ops::Range;

use egui::{
    Color32, Event, MouseWheelUnit, PointerButton, Pos2, Rect, Role, Sense, Stroke, StrokeKind, Ui,
    WidgetInfo, pos2, vec2,
};
use fm_core::{GridSource, ItemId};

use crate::text::fit_name;
use crate::theme::{Icon, RING, TextStyle, Theme, icon, radius, size, space};

pub use layout::{GridLayout, Move};
pub use selection::Selection;

/// Sides of the picture square that the user can choose from.
pub const EDGES: [f32; 6] = [96.0, 128.0, 160.0, 208.0, 256.0, 320.0];
/// Between the frame and its outline.
const OUTLINE_GAP: f32 = 3.0;
/// Seconds after which typed letters start a new name.
const TYPED_FOR: f64 = 1.0;
/// Side of the sign for playing.
const MARK: f32 = 10.0;
/// Room for the pointer around the scroll bar.
const BAR_ROOM: f32 = 12.0;
const BAR_LEAST: f32 = 32.0;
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
    typed: Typed,
}

/// A selection rectangle that is being drawn.
#[derive(Clone, Debug)]
struct Band {
    from: (f32, f64),
    to: (f32, f64),
    /// What was chosen before.
    base: Selection,
}

#[derive(Clone, Debug, Default)]
struct Typed {
    text: String,
    at: f64,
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
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CellFill {
    /// The picture is drawn by somebody else below the grid.
    Picture,
    /// A plate with an icon until the picture is there.
    Plate(Icon),
    /// Only an icon.
    Icon(Icon),
}

/// What the user did in a pass, and what the pass has drawn.
#[derive(Clone, Debug, Default)]
pub struct GridOut {
    /// Double click or middle click.
    pub open: Option<ItemId>,
    /// The button went down on this one.
    pub pressed: Option<ItemId>,
    /// Steps of `Ctrl` with the wheel, positive for larger cells, and where the pointer was.
    pub resize: Option<(i32, Pos2)>,
    /// The visible cells with the places of their pictures in points of the window. The hidden one
    /// is missing.
    pub cells: Vec<(ItemId, Rect)>,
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
        let bar = Rect::from_min_max(pos2(area.right() - BAR_ROOM, area.top()), area.max);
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
        out
    }

    fn wheel(&mut self, ui: &Ui, area: Rect, out: &mut GridOut) {
        if !ui.rect_contains_pointer(area) {
            return;
        }
        let (delta, notches, at) = ui.input(|input| {
            let mut notches = 0.0;
            for event in &input.events {
                if let Event::MouseWheel {
                    unit: MouseWheelUnit::Line,
                    delta,
                    modifiers,
                    ..
                } = event
                    && modifiers.command
                {
                    notches += delta.y;
                }
            }
            let at = input.pointer.latest_pos();
            (input.smooth_scroll_delta().y, notches, at)
        });
        if notches != 0.0 {
            out.resize = at.map(|at| (notches.signum() as i32, at));
        }
        if delta != 0.0 {
            self.scroll_to(self.scroll - f64::from(delta));
        }
    }

    /// Letters jump to the next name that begins with them.
    fn type_name(&mut self, ui: &Ui, source: &dyn GridSource, focus: &mut Option<ItemId>) {
        if ui.ctx().text_edit_focused() || ui.ctx().any_popup_open() {
            return;
        }
        let (typed, now) = ui.input(|input| {
            let texts = input.events.iter().filter_map(|event| match event {
                Event::Text(text) => Some(text.as_str()),
                _ => None,
            });
            (texts.collect::<String>(), input.time)
        });
        if typed.is_empty() {
            return;
        }
        if now - self.typed.at > TYPED_FOR {
            self.typed.text.clear();
        }
        // No name begins with a space.
        if self.typed.text.is_empty() && typed.trim().is_empty() {
            return;
        }
        self.typed.at = now;
        self.typed.text.push_str(&typed.to_lowercase());
        let len = source.len();
        let at = focus.and_then(|item| source.index_of(item)).unwrap_or(0);
        // The first letter goes on to another item, the next ones may stay.
        let skip = usize::from(focus.is_some() && self.typed.text.chars().count() == 1);
        let mut indices = (0..len).map(|step| (at + skip + step) % len);
        let begins = |index: &usize| {
            let row = source.item_at(*index).and_then(|item| source.row(item));
            row.is_some_and(|row| {
                let mut name = row.name.chars().flat_map(char::to_lowercase);
                self.typed.text.chars().all(|c| name.next() == Some(c))
            })
        };
        if let Some(index) = indices.find(begins)
            && let Some(item) = source.item_at(index)
        {
            self.selection.only(item);
            *focus = Some(item);
            self.reveal(index);
        }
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
        if response.double_clicked() || response.clicked_by(PointerButton::Middle) {
            out.open = under.map(|(_, item)| item);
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

    fn scroll_bar(&mut self, ui: &Ui, area: Rect, bar: &egui::Response) {
        let most = self.layout.max_scroll();
        if most <= 0.0 {
            return;
        }
        let height = f64::from(area.height());
        let handle = (height * height / (height + most)).max(f64::from(BAR_LEAST));
        let way = (height - handle).max(1.0);
        if bar.dragged() {
            let delta = f64::from(bar.drag_delta().y);
            self.scroll_to(self.scroll + delta * most / way);
        }
        let theme = Theme::of(ui.ctx());
        let held = bar.hovered() || bar.dragged();
        let (width, color) = if held {
            (space::S8, theme.color.line_strong)
        } else {
            (space::S4, theme.color.pressed)
        };
        let top = area.top() + (self.scroll / most * way) as f32;
        let right = area.right() - space::S2;
        let rect = Rect::from_min_max(pos2(right - width, top), pos2(right, top + handle as f32));
        ui.painter().rect_filled(rect, width / 2.0, color);
    }

    #[expect(clippy::too_many_arguments, reason = "one step of `show`")]
    fn cells(
        &self,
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
                    CellFill::Plate(icon) => {
                        painter.rect_filled(frame, radius::MEDIA, color.panel);
                        icon.paint(&painter, frame.center(), size::ICON_STATE, color.text_muted);
                    }
                    CellFill::Icon(icon) => {
                        let side = frame.width().min(frame.height());
                        icon.paint(&painter, frame.center(), side, color.text_secondary);
                    }
                }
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
            }

            let (style, ink) = if selected {
                (TextStyle::BodyStrong, color.text)
            } else if under == Some(item) {
                (TextStyle::Small, color.text)
            } else {
                (TextStyle::Small, color.text_muted)
            };
            let height = TextStyle::Small.line_height();
            let top = corner.y + edge + layout::CAPTION_GAP;
            // The name is centred in what the length leaves.
            let mut room = edge;
            if let Some(length) = &look.length {
                let job = TextStyle::Small.line(length.as_str(), color.text_muted, f32::INFINITY);
                let galley = painter.layout_job(job);
                let left = corner.x + edge - galley.size().x;
                let at = pos2(left, top + (height - galley.size().y) / 2.0);
                painter.galley(at, galley, color.text_muted);
                let sign = pos2(left - space::S2 - MARK / 2.0, top + height / 2.0);
                icon::PLAY_FILL.paint(&painter, sign, MARK, color.text_muted);
                room = left - space::S2 - MARK - space::S4 - corner.x;
            }
            let line = |text: &str, style: TextStyle, top: f32, height: f32, ink, room: f32| {
                let galley = painter.layout_job(style.line(text, ink, f32::INFINITY));
                let size = galley.size();
                let middle = corner.x + room / 2.0;
                let at = pos2(middle - size.x / 2.0, top + (height - size.y) / 2.0);
                painter.galley(at, galley, ink);
            };
            let fitted = fit_name(ui.ctx(), row.name, style, room);
            line(&fitted.text, style, top, height, ink, room);
            if let Some(detail) = look.detail.filter(|_| self.layout.has_two_lines()) {
                let below = TextStyle::Figure.line_height();
                line(
                    &detail,
                    TextStyle::Figure,
                    top + height,
                    below,
                    color.text_muted,
                    edge,
                );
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
        harness.event(Event::Text("p99999".into()));
        harness.run();
        assert_eq!(chosen(&harness), [99_999]);
        assert!(harness.state().grid.scroll() > 1_000_000.0);
    }
}
