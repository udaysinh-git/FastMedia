//! The items of a folder as one row of thumbnails, with the current one in the middle.
//!
//! Widths differ and are known only for items whose picture was seen. So the row is laid out from
//! the frame in the middle outwards, and an item that gets its shape moves only what is behind it.

use std::ops::Range;

use egui::{Align2, Id, Rect, Role, Sense, Shape, Stroke, StrokeKind, Ui, WidgetInfo, pos2, vec2};
use fm_core::{GridSource, ItemId, MediaKind};

use crate::grid::kind_icon;
use crate::theme::{RING, Theme, radius, size, space, surface};
use crate::widgets::tooltip;

/// Points.
const HEIGHT: f32 = 72.0;
const WIDTH: Range<f32> = 48.0..128.0;
const GAP: f32 = space::S8;
const BAR: f32 = 2.0;
/// Free at both ends, for the pin and so that the middle stays in the middle.
const ENDS: f32 = 40.0;
/// The bar never gets shorter.
const MARK: f32 = space::S24;
/// The wheel goes further than in a list, since the row is long.
const WHEEL: f32 = 3.0;

/// How an item looks.
#[derive(Clone, Copy, Debug, Default)]
pub struct FrameLook {
    /// Width by height, once it is known.
    pub aspect: Option<f32>,
    /// The picture is there and is drawn by the owner.
    pub ready: bool,
}

/// Where the row stands.
#[derive(Clone, Debug, Default)]
pub struct Filmstrip {
    /// The item that the row was centred on last.
    focus: Option<ItemId>,
    /// The frame nearest to the middle.
    anchor: Option<ItemId>,
    index: usize,
    /// From the middle of the row to that of the anchor.
    offset: f32,
}

/// What a pass has shown.
#[derive(Clone, Debug, Default)]
pub struct FilmstripOut {
    pub frames: Vec<(ItemId, Rect)>,
    /// Positions of the frames in the source.
    pub visible: Range<usize>,
    /// A click on this position.
    pub chosen: Option<usize>,
}

struct Row<'a> {
    source: &'a dyn GridSource,
    look: &'a dyn Fn(ItemId) -> FrameLook,
}

impl Row<'_> {
    /// Folders stand before the files and have no place here.
    fn item(&self, index: usize) -> Option<(ItemId, MediaKind)> {
        let item = self.source.item_at(index)?;
        let kind = self.source.row(item)?.kind;
        (kind != MediaKind::Folder).then_some((item, kind))
    }

    fn width(&self, index: usize) -> Option<f32> {
        let (item, kind) = self.item(index)?;
        let usual = match kind {
            MediaKind::Image => 3.0 / 2.0,
            MediaKind::Video => 16.0 / 9.0,
            _ => 1.0,
        };
        let aspect = (self.look)(item).aspect.unwrap_or(usual);
        Some((HEIGHT * aspect).clamp(WIDTH.start, WIDTH.end).round())
    }

    /// Between the middles of two neighbours.
    fn step(&self, from: usize, to: usize) -> Option<f32> {
        Some((self.width(from)? + self.width(to)?) / 2.0 + GAP)
    }
}

impl Filmstrip {
    /// Follows the item in focus and the wheel.
    fn settle(&mut self, row: &Row<'_>, focus: Option<ItemId>, wheel: f32) {
        let index_of = |item: Option<ItemId>| row.source.index_of(item?);
        let is_new = self.focus != focus;
        self.focus = focus;
        match index_of(self.anchor).filter(|_| !is_new) {
            Some(index) => self.index = index,
            None => {
                let last = row.source.len().saturating_sub(1);
                self.index = index_of(focus).unwrap_or(self.index.min(last));
                self.offset = 0.0;
            }
        }
        self.offset += wheel;
        // The anchor stays the frame nearest to the middle.
        loop {
            let (to, way) = if self.offset < 0.0 {
                (self.index.checked_add(1), 1.0)
            } else {
                (self.index.checked_sub(1), -1.0)
            };
            let Some((to, step)) = to.and_then(|to| Some((to, row.step(self.index, to)?))) else {
                // The end of the row.
                self.offset = 0.0;
                break;
            };
            if self.offset.abs() <= step / 2.0 {
                break;
            }
            self.index = to;
            self.offset += way * step;
        }
        self.anchor = row.source.item_at(self.index);
    }

    /// Draws the row into `area`, around the middle of the window. `media` gets the frames and
    /// gives the shape that draws the pictures which are there.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        area: Rect,
        source: &dyn GridSource,
        focus: Option<ItemId>,
        look: &dyn Fn(ItemId) -> FrameLook,
        media: impl FnOnce(&[(ItemId, Rect)]) -> Option<Shape>,
    ) -> FilmstripOut {
        let row = Row { source, look };
        let wheel = if ui.rect_contains_pointer(area) {
            let delta = ui.input(|input| input.smooth_scroll_delta());
            (delta.x + delta.y) * WHEEL
        } else {
            0.0
        };
        self.settle(&row, focus, wheel);
        let room = area.with_max_y(area.bottom() - BAR);
        let room = room.shrink2(vec2(ENDS, 0.0));
        let middle = pos2(room.center().x + self.offset, room.center().y);
        let mut frames: Vec<(usize, ItemId, MediaKind, Rect)> = Vec::new();
        let frame = |index: usize, left: Option<f32>, right: Option<f32>| {
            let (item, kind) = row.item(index)?;
            let width = row.width(index)?;
            let x = left
                .or(right.map(|right| right - width))
                .unwrap_or(middle.x - width / 2.0);
            let rect = Rect::from_min_size(pos2(x, middle.y - HEIGHT / 2.0), vec2(width, HEIGHT));
            // On whole points, or the pictures are blurred.
            let rect = Rect::from_min_size(rect.min.round(), rect.size());
            Some((index, item, kind, rect))
        };
        if let Some(first) = frame(self.index, None, None) {
            let mut last = first.3;
            for index in (0..self.index).rev() {
                let Some(next) = frame(index, None, Some(last.left() - GAP)) else {
                    break;
                };
                last = next.3;
                if last.right() < room.left() {
                    break;
                }
                frames.push(next);
            }
            frames.reverse();
            last = first.3;
            frames.push(first);
            for index in self.index + 1..source.len() {
                let Some(next) = frame(index, Some(last.right() + GAP), None) else {
                    break;
                };
                last = next.3;
                if last.left() > room.right() {
                    break;
                }
                frames.push(next);
            }
        }

        let theme = Theme::of(ui.ctx());
        let color = theme.on(surface(ui));
        let painter = ui.painter().with_clip_rect(ui.clip_rect().intersect(room));
        for (_, item, kind, rect) in &frames {
            if !look(*item).ready {
                painter.rect_filled(*rect, radius::MEDIA, color.raised);
                let icon = kind_icon(*kind);
                icon.paint(&painter, rect.center(), size::ICON_BUTTON, color.text_muted);
            }
        }
        let places: Vec<_> = frames
            .iter()
            .map(|(_, item, _, rect)| (*item, *rect))
            .collect();
        if let Some(shape) = media(&places) {
            painter.add(shape);
        }
        let mut chosen = None;
        for (index, item, _, rect) in &frames {
            let name = source.row(*item).map(|row| row.name).unwrap_or_default();
            let place = rect.intersect(room);
            let response = ui.interact(place, Id::unique(("film frame", item)), Sense::click());
            let is_current = focus == Some(*item);
            response.widget_info(|| WidgetInfo::selected(Role::Button, true, is_current, name));
            tooltip(&response, name, None);
            if response.clicked() {
                chosen = Some(*index);
            }
            let line = if is_current {
                Some(Stroke::new(RING, color.accent))
            } else {
                let is_over = response.hovered() || response.has_focus();
                is_over.then(|| Stroke::new(theme.line_width(), color.text))
            };
            if let Some(line) = line {
                painter.rect_stroke(*rect, radius::MEDIA, line, StrokeKind::Outside);
            }
        }
        self.bar(ui, area, source.len());
        FilmstripOut {
            visible: match (frames.first(), frames.last()) {
                (Some((first, ..)), Some((last, ..))) => *first..last + 1,
                _ => 0..0,
            },
            frames: places,
            chosen,
        }
    }

    /// The position in the set.
    fn bar(&self, ui: &Ui, area: Rect, len: usize) {
        let color = Theme::of(ui.ctx()).on(surface(ui));
        let line = Rect::from_min_max(pos2(area.left(), area.bottom() - BAR), area.max);
        ui.painter().rect_filled(line, 0.0, color.line);
        if len < 2 {
            return;
        }
        let width = (line.width() / len as f32).clamp(MARK, line.width());
        let part = self.index as f32 / (len - 1) as f32;
        let left = pos2(line.left() + (line.width() - width) * part, line.top());
        let mark = Align2::LEFT_TOP.anchor_size(left, vec2(width, BAR));
        ui.painter().rect_filled(mark, 0.0, color.text_secondary);
    }
}
