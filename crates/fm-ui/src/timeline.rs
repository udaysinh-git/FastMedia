//! The line of a film or a song: what was played, where the chapters are, and the way to
//! another place in it.

use std::ops::Range;
use std::time::Duration;

use egui::{
    Align2, Color32, CornerRadius, CursorIcon, Event, MouseWheelUnit, Pos2, Rect, Response, Role,
    Sense, Ui, Vec2, WidgetInfo, pos2, vec2,
};

use crate::t;
use crate::text::duration;
use crate::theme::{RING, TextStyle, Theme, radius, size, space, surface};
use crate::widgets::{accent, last_input_was_key};

/// Height of the area that takes the pointer.
pub const HEIGHT: f32 = 24.0;
const LINE: f32 = 4.0;
const LINE_HOVER: f32 = 6.0;
/// Marks of the A-B loop.
const MARK: Vec2 = vec2(2.0, 12.0);
/// A bookmark.
const TICK: Vec2 = vec2(2.0, 8.0);
const CHAPTER_GAP: f32 = 2.0;
/// Below this length the times have tenths.
const SHORT: Duration = Duration::from_secs(10);
/// What a trackpad sends in place of one line of a wheel.
const POINTS_PER_LINE: f32 = 50.0;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TimelineModel {
    pub position: Duration,
    /// Zero while it is not known. Then the line takes no input.
    pub length: Duration,
    /// Parts that are loaded.
    pub cached: Vec<Range<Duration>>,
    /// Start and title, in rising order.
    pub chapters: Vec<(Duration, Option<String>)>,
    /// The ends of the A-B loop.
    pub loop_points: [Option<Duration>; 2],
    /// Bookmarks, as small ticks.
    pub marks: Vec<Duration>,
    /// What the film shows under the pointer, with its size in points. It lies over the time there.
    pub preview: Option<(egui::TextureId, Vec2)>,
}

/// What the user wants.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TimelineEvent {
    /// While the line is dragged: somewhere near is good enough.
    Scrub(Duration),
    /// After a click or at the end of a drag: exactly there.
    Seek(Duration),
}

pub struct TimelineOutput {
    pub response: Response,
    pub event: Option<TimelineEvent>,
    /// The time to write beside the line. It follows a drag at once.
    pub position: Duration,
    /// The time under the pointer.
    pub hover: Option<Duration>,
}

/// As wide as the space there is, and [`HEIGHT`] high. `label` is where the time over the pointer
/// ends at the bottom.
pub fn timeline(ui: &mut Ui, model: &TimelineModel, label: f32) -> TimelineOutput {
    let theme = Theme::of(ui.ctx());
    let color = theme.on(surface(ui));
    let room = vec2(ui.available_width(), HEIGHT);
    let live = !model.length.is_zero();
    let sense = if live {
        Sense::click_and_drag()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(room, sense);
    let time_at = |pointer: Pos2| {
        let part = (pointer.x - rect.left()) / rect.width().max(1.0);
        model.length.mul_f32(part.clamp(0.0, 1.0))
    };
    let pointer = response.interact_pointer_pos().filter(|_| live);
    let held = response.is_pointer_button_down_on() || response.dragged();
    let position = match pointer {
        Some(pointer) if held || response.drag_stopped() => time_at(pointer),
        _ => model.position.min(model.length),
    };
    let last = response.id.with("scrubbed");
    let event = pointer.and_then(|pointer| {
        let at = time_at(pointer);
        if response.drag_stopped() || response.clicked() {
            ui.data_mut(|data| data.remove::<Duration>(last));
            Some(TimelineEvent::Seek(at))
        } else if response.dragged() {
            // A pointer that rests asks for nothing.
            let before = ui.data(|data| data.get_temp::<Duration>(last));
            ui.data_mut(|data| data.insert_temp(last, at));
            (before != Some(at)).then_some(TimelineEvent::Scrub(at))
        } else {
            None
        }
    });

    let seconds = position.as_secs_f64();
    response.widget_info(|| WidgetInfo::slider(live, seconds, t!("playback-position")));
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_min_numeric_value(0.0);
        node.set_max_numeric_value(model.length.as_secs_f64());
        node.set_value(duration(position));
    });

    let hovered = live && (response.hovered() || held);
    let height = if hovered { LINE_HOVER } else { LINE };
    let line = Rect::from_center_size(rect.center(), vec2(rect.width(), height));
    let painter = ui.painter();
    let x_of = |time: Duration| {
        let part = time.as_secs_f32() / model.length.as_secs_f32();
        let part = if part.is_finite() { part } else { 0.0 };
        line.left() + line.width() * part.clamp(0.0, 1.0)
    };
    for piece in pieces(line, model.chapters.iter().map(|(at, _)| x_of(*at))) {
        let fill = |from: f32, to: f32, color: Color32| {
            let part = Rect::from_x_y_ranges(from..=to, piece.y_range()).intersect(piece);
            if part.is_positive() {
                painter.rect_filled(part, 0.0, color);
            }
        };
        fill(piece.left(), piece.right(), color.line);
        for part in &model.cached {
            fill(x_of(part.start), x_of(part.end), color.text_muted);
        }
        fill(piece.left(), x_of(position), color.accent);
    }
    for at in model.marks.iter().filter(|_| live) {
        let tick = Rect::from_center_size(pos2(x_of(*at), line.center().y), TICK);
        painter.rect_filled(tick, 0.0, color.text_muted);
    }
    for at in model.loop_points.into_iter().flatten().filter(|_| live) {
        let mark = Rect::from_center_size(pos2(x_of(at), line.center().y), MARK);
        painter.rect_filled(mark, 0.0, color.text);
    }
    if response.has_focus() && last_input_was_key(ui.ctx()) {
        let ring = egui::Stroke::new(RING, accent(ui));
        let place = Rect::from_center_size(rect.center(), vec2(rect.width(), space::S12));
        let corners = CornerRadius::same(radius::CONTROL as u8);
        painter.rect_stroke(place.expand(RING), corners, ring, egui::StrokeKind::Outside);
    }

    let over = if held { pointer } else { response.hover_pos() };
    let over = over.filter(|_| hovered);
    if let Some(over) = over {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        time_label(ui, model, time_at(over), over.x, label);
    }
    TimelineOutput {
        response,
        event,
        position,
        hover: over.map(time_at),
    }
}

/// The parts of the line between the chapters.
fn pieces(line: Rect, chapters: impl Iterator<Item = f32>) -> Vec<Rect> {
    let mut from = line.left();
    let mut pieces = Vec::new();
    let half = CHAPTER_GAP / 2.0;
    for x in chapters {
        // The first chapter starts with the file, and a gap at the end of the line is none.
        if x - half <= from || x + half >= line.right() {
            continue;
        }
        pieces.push(Rect::from_x_y_ranges(from..=x - half, line.y_range()));
        from = x + half;
    }
    pieces.push(Rect::from_x_y_ranges(from..=line.right(), line.y_range()));
    pieces
}

/// Over the pointer: the picture there, the time and the name of the chapter.
fn time_label(ui: &Ui, model: &TimelineModel, at: Duration, x: f32, bottom: f32) {
    let color = Theme::of(ui.ctx()).on(surface(ui));
    let mut chapters = model.chapters.iter().rev();
    let chapter = chapters.find(|(start, _)| *start <= at);
    let mut text = clock(at, model.length);
    if let Some((_, Some(title))) = chapter {
        text = format!("{text}  {title}");
    }
    let job = TextStyle::Small.line(text.as_str(), color.text, size::MENU_MAX);
    let galley = ui.painter().layout_job(job);
    let line = vec2(galley.size().x + 2.0 * space::S8, size::PLATE);
    let picture = model.preview.map_or(Vec2::ZERO, |(_, size)| size);
    let room = vec2(line.x.max(picture.x), line.y + picture.y);
    let window = ui.ctx().content_rect();
    let half = room.x / 2.0;
    let left = window.left() + half + space::S4;
    let x = x.min(window.right() - half - space::S4).max(left);
    let plate = Align2::CENTER_BOTTOM.anchor_size(pos2(x, bottom), room);
    let painter = ui.painter().with_clip_rect(window);
    painter.rect_filled(plate, radius::CONTROL, color.overlay);
    if let Some((texture, size)) = model.preview {
        let top = plate.center_top() + vec2(0.0, size.y / 2.0);
        let corners = CornerRadius {
            sw: 0,
            se: 0,
            ..CornerRadius::same(radius::CONTROL as u8)
        };
        egui::Image::new((texture, size))
            .corner_radius(corners)
            .paint_at(ui, Rect::from_center_size(top, size));
    }
    let middle = plate.center_bottom() - vec2(0.0, line.y / 2.0);
    painter.galley(middle - galley.size() / 2.0, galley, color.text);
}

/// A time beside the line. A click on it changes what it shows, which it remembers. Returns
/// whether it shows the second form.
pub(crate) fn time_text(ui: &mut Ui, width: f32, name: &str, text: impl Fn(bool) -> String) {
    let theme = Theme::of(ui.ctx());
    let color = theme.on(surface(ui));
    let (rect, response) = ui.allocate_exact_size(vec2(width, HEIGHT), Sense::click());
    let id = response.id.with("other form");
    let mut other = ui.data(|data| data.get_temp::<bool>(id)).unwrap_or(false);
    if response.clicked() {
        other = !other;
        ui.data_mut(|data| data.insert_temp(id, other));
    }
    let text = text(other);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("{name}, {text}")));
    let ink = if response.hovered() {
        color.text
    } else {
        color.text_secondary
    };
    let job = TextStyle::Figure.line(text.as_str(), ink, f32::INFINITY);
    let galley = ui.painter().layout_job(job);
    let at = rect.center() - galley.size() / 2.0;
    ui.painter().galley(at, galley, ink);
    if response.has_focus() && last_input_was_key(ui.ctx()) {
        let ring = egui::Stroke::new(RING, accent(ui));
        let corners = CornerRadius::same(radius::CONTROL as u8);
        ui.painter()
            .rect_stroke(rect, corners, ring, egui::StrokeKind::Inside);
    }
}

/// The time as text. Something so short that whole seconds say little gets tenths, `0:00.7`.
pub(crate) fn clock(time: Duration, length: Duration) -> String {
    if (Duration::from_nanos(1)..SHORT).contains(&length) {
        format!("{}.{}", duration(time), time.subsec_millis() / 100)
    } else {
        duration(time)
    }
}

/// `1:02.250`
pub(crate) fn exact(time: Duration) -> String {
    format!("{}.{:03}", duration(time), time.subsec_millis())
}

/// Notches of the wheel in this pass, positive away from the user.
pub fn wheel(ui: &Ui) -> f32 {
    ui.input(|input| {
        let turns = input.events.iter().filter_map(|event| match event {
            Event::MouseWheel { unit, delta, .. } => Some(match unit {
                MouseWheelUnit::Point => delta.y / POINTS_PER_LINE,
                MouseWheelUnit::Line | MouseWheelUnit::Page => delta.y,
            }),
            _ => None,
        });
        turns.sum()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapters_cut_the_line() {
        let line = Rect::from_min_size(pos2(100.0, 0.0), vec2(200.0, 4.0));
        let pieces = pieces(line, [100.0, 150.0, 300.0].into_iter());
        let sides: Vec<_> = pieces.iter().map(|p| (p.left(), p.right())).collect();
        assert_eq!(sides, [(100.0, 149.0), (151.0, 300.0)]);
    }

    #[test]
    fn a_short_clip_has_tenths() {
        let at = Duration::from_millis;
        assert_eq!(clock(at(0), at(708)), "0:00.0");
        assert_eq!(clock(at(708), at(708)), "0:00.7");
        assert_eq!(clock(at(708), at(12_000)), "0:00");
        assert_eq!(clock(at(0), at(0)), "0:00");
    }

    #[test]
    fn an_exact_time_has_milliseconds() {
        assert_eq!(exact(Duration::from_millis(62_250)), "1:02.250");
    }
}
