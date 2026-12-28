//! What stands in the middle of the viewer while music plays: the place of the cover, the title and
//! who made it, and the songs that come next.

use std::ops::Range;
use std::time::Duration;

use egui::{
    Align2, CursorIcon, Id, Rect, Role, ScrollArea, Sense, Stroke, Ui, UiBuilder, WidgetInfo, pos2,
    vec2,
};

use crate::t;
use crate::text::duration;
use crate::theme::{TextStyle, Theme, icon, radius, size, space};
use crate::widgets::tooltip;

/// Where there is no cover.
const ICON: f32 = 48.0;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AudioModel {
    pub title: String,
    pub artist: Option<String>,
    pub album: Option<String>,
    /// Draws a plate with an icon. The cover itself is no part of the interface.
    pub no_cover: bool,
}

/// The two rectangles in points. The theme is one for the canvas behind the text.
pub fn audio(ui: &Ui, theme: &Theme, model: &AudioModel, cover: Rect, text: Rect) {
    let color = &theme.color;
    if model.no_cover {
        let painter = ui.painter();
        painter.rect_filled(cover, radius::COVER, color.panel);
        icon::MUSIC_NOTE.paint(painter, cover.center(), ICON, color.text_muted);
    }
    let parts = [model.artist.as_deref(), model.album.as_deref()];
    let who: Vec<&str> = parts.into_iter().flatten().collect();
    let who = who.join(", ");
    let mut lines = vec![(model.title.as_str(), TextStyle::Title, color.text)];
    if !who.is_empty() {
        lines.push((&who, TextStyle::Body, color.text_secondary));
    }
    let height: f32 = lines.iter().map(|(_, style, _)| style.line_height()).sum();
    let height = height + space::S4 * (lines.len() - 1) as f32;
    let mut top = text.center().y - height / 2.0;
    for (line, style, ink) in lines {
        let galley = ui.painter().layout_job(style.line(line, ink, text.width()));
        let place = Rect::from_min_size(pos2(text.left(), top), galley.size());
        let response = ui.interact(place, ui.scope_id().with(line), Sense::hover());
        response.widget_info(|| WidgetInfo::labeled(Role::Label, true, line));
        let cut = galley.elided;
        ui.painter().galley(place.min, galley, ink);
        if cut {
            tooltip(&response, line, None);
        }
        top += style.line_height() + space::S4;
    }
}

/// A line of the queue.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct QueueRow {
    pub number: u32,
    pub title: String,
    pub length: Option<Duration>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum QueueAction {
    Play(usize),
    Remove(usize),
    /// From one position to another.
    Move(usize, usize),
}

/// The queue as a list, for which only the rows on screen are asked for. Returns them too. The
/// theme is one for the canvas behind the list.
pub fn queue(
    ui: &mut Ui,
    theme: &Theme,
    place: Rect,
    (count, playing): (usize, Option<usize>),
    row: impl Fn(usize) -> QueueRow,
) -> (Option<QueueAction>, Range<usize>) {
    let color = &theme.color;
    let height = theme.row_height();
    let mut action = None;
    let mut shown = 0..0;
    let builder = UiBuilder::new().max_rect(place).id_salt("queue");
    ui.scope_builder(builder, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut area = ScrollArea::vertical().auto_shrink(false);
        // The one that plays comes into view when it begins.
        let id = Id::unique("queue playing");
        let known = ui.data(|data| data.get_temp::<Option<usize>>(id));
        if known != Some(playing) {
            ui.data_mut(|data| data.insert_temp(id, playing));
            if let Some(playing) = playing {
                let above = (place.height() - height) / 2.0;
                area = area.vertical_scroll_offset((playing as f32 * height - above).max(0.0));
            }
        }
        area.show_rows(ui, height, count, |ui, rows| {
            shown = rows.clone();
            let start = ui.max_rect().top() - rows.start as f32 * height;
            for index in rows {
                let QueueRow {
                    number,
                    title,
                    length,
                } = row(index);
                let is_playing = playing == Some(index);
                let room = vec2(ui.available_width(), height);
                let (rect, response) = ui.allocate_exact_size(room, Sense::click_and_drag());
                response.widget_info(|| {
                    WidgetInfo::selected(Role::Button, true, is_playing, title.as_str())
                });
                let over = ui.rect_contains_pointer(rect);
                if over || response.has_focus() {
                    ui.painter().rect_filled(rect, radius::CONTROL, color.hover);
                }
                let ink = if is_playing { color.accent } else { color.text };
                let faint = color.text_secondary;
                let middle = rect.center().y;
                let first = pos2(rect.left() + space::S16, middle);
                if is_playing {
                    icon::MUSIC_NOTE.paint(ui.painter(), first, size::ICON_ROW, ink);
                } else {
                    let line = TextStyle::Figure.line(&number.to_string(), faint, f32::INFINITY);
                    let galley = ui.painter().layout_job(line);
                    let at = Align2::CENTER_CENTER.anchor_size(first, galley.size());
                    ui.painter().galley(at.min, galley, faint);
                }
                let mut right = rect.right() - space::S8;
                let mut removed = false;
                if over && !is_playing && !response.dragged() {
                    let side = size::ICON_ROW + space::S4;
                    let place =
                        Align2::RIGHT_CENTER.anchor_size(pos2(right, middle), [side; 2].into());
                    let name = t!("queue-remove");
                    let button = ui.interact(place, response.id.with("remove"), Sense::click());
                    button.widget_info(|| WidgetInfo::labeled(Role::Button, true, &name));
                    let ink = if button.hovered() { color.text } else { faint };
                    icon::X.paint(ui.painter(), place.center(), size::ICON_ROW, ink);
                    tooltip(&button, &name, None);
                    removed = button.clicked();
                    right = place.left() - space::S8;
                } else if let Some(length) = length {
                    let line = TextStyle::Figure.line(&duration(length), faint, f32::INFINITY);
                    let galley = ui.painter().layout_job(line);
                    let at = Align2::RIGHT_CENTER.anchor_size(pos2(right, middle), galley.size());
                    right = at.left() - space::S8;
                    ui.painter().galley(at.min, galley, faint);
                }
                let left = rect.left() + space::S32;
                let line = TextStyle::Body.line(&title, ink, (right - left).max(0.0));
                let galley = ui.painter().layout_job(line);
                let top = middle - galley.size().y / 2.0;
                ui.painter().galley(pos2(left, top), galley, ink);

                if removed {
                    action = Some(QueueAction::Remove(index));
                } else if response.clicked() {
                    action = Some(QueueAction::Play(index));
                }
                let Some(pointer) = response.interact_pointer_pos() else {
                    continue;
                };
                let gap = ((pointer.y - start) / height).round().max(0.0) as usize;
                let gap = gap.min(count);
                if response.dragged() {
                    ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
                    let y = start + gap as f32 * height;
                    let stroke = Stroke::new(2.0, color.accent);
                    ui.painter().hline(rect.x_range(), y, stroke);
                } else if response.drag_stopped() {
                    // The row leaves its old place first.
                    let to = if gap > index { gap - 1 } else { gap };
                    if to != index {
                        action = Some(QueueAction::Move(index, to));
                    }
                }
            }
        });
    });
    (action, shown)
}
