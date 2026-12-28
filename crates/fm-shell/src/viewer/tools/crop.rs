//! The frame that says which part of a picture stays, and the slider that makes a horizon level.

use egui::{
    Align2, Color32, CursorIcon, Id, Order, Painter, Pos2, Stroke, StrokeKind, Ui, pos2, vec2,
};
use fm_canvas::ViewTransform;
use fm_core::{ItemId, Orientation, Size};
use fm_engine::Crop;
use fm_ui::t;
use fm_ui::theme::{ControlKind, TextStyle, space};
use fm_ui::widgets::{Button, Segments, Slider, Text, plate};
use winit::event::MouseButton;

use crate::commands::Command;
use crate::media::{Handled, PointerEvent, PointerKind, ViewCx};
use crate::redraw::Dirty;
use crate::screen::ScreenOut;

/// How near to an edge a press takes it, in points.
const NEAR: f64 = 14.0;
/// Of a side, in pixels of the picture.
const SMALLEST: f64 = 8.0;
/// Degrees to each side.
const MOST_ANGLE: f64 = 45.0;
/// Around the picture while the frame is there, in points. The upper part has the slider.
pub(super) const MARGIN: f32 = 72.0;

/// Width to height. The first keeps nothing, the second that of the picture.
const RATIOS: [Option<f64>; 6] = [
    None,
    None,
    Some(1.0),
    Some(4.0 / 3.0),
    Some(3.0 / 2.0),
    Some(16.0 / 9.0),
];

/// While the frame is open.
#[derive(Clone, Debug)]
pub(super) struct Tool {
    pub item: ItemId,
    /// Of the upright picture. Empty until the first frame.
    pub picture: Size,
    pub crop: Crop,
    /// What the user wanted before an angle made it smaller.
    wish: Crop,
    ratio: usize,
    held: Option<Held>,
    /// What the pointer is over, as in [`Held`].
    over: Option<[f64; 2]>,
    /// What the last frame showed.
    pub view: Option<ViewTransform>,
}

#[derive(Clone, Copy, Debug)]
struct Held {
    /// -1 for the left or upper edge, 1 for the other one, 0 for none.
    edges: [f64; 2],
    start: Crop,
    /// Since then, in pixels of the picture.
    moved: [f64; 2],
}

fn between(from: &Crop, to: &Crop, amount: f64) -> Crop {
    let mix = |a: f64, b: f64| a + (b - a) * amount;
    Crop {
        left: mix(from.left, to.left),
        top: mix(from.top, to.top),
        width: mix(from.width, to.width),
        height: mix(from.height, to.height),
        angle: to.angle,
    }
}

/// As far from `from` to `to` as the picture goes. `from` lies inside, and the picture has no
/// holes, so the way ends once.
fn limit(from: &Crop, to: &Crop, picture: Size) -> Crop {
    if to.is_inside(picture) {
        return *to;
    }
    let (mut inside, mut outside) = (0.0, 1.0);
    for _ in 0..30 {
        let middle = (inside + outside) / 2.0;
        if between(from, to, middle).is_inside(picture) {
            inside = middle;
        } else {
            outside = middle;
        }
    }
    between(from, to, inside)
}

/// Nothing at one point.
fn dot(x: f64, y: f64, angle: f64) -> Crop {
    Crop {
        left: x,
        top: y,
        width: 0.0,
        height: 0.0,
        angle,
    }
}

/// An edge or a corner goes with the pointer, or the whole frame when there is none.
fn dragged(held: &Held, ratio: Option<f64>, picture: Size) -> Crop {
    let start = &held.start;
    let [dx, dy] = held.moved;
    let [ex, ey] = held.edges;
    if held.edges == [0.0, 0.0] {
        let across = Crop {
            left: start.left + dx,
            ..*start
        };
        let across = limit(start, &across, picture);
        let both = Crop {
            top: start.top + dy,
            ..across
        };
        return limit(&across, &both, picture);
    }
    let width = (start.width + ex * dx).max(SMALLEST);
    let height = (start.height + ey * dy).max(SMALLEST);
    // The edge that is not held stays, and without one the middle does.
    let place = |edge: f64, first: f64, old: f64, new: f64| match edge {
        e if e < 0.0 => first + old - new,
        e if e > 0.0 => first,
        _ => first + (old - new) / 2.0,
    };
    let of_size = |width: f64, height: f64| Crop {
        left: place(ex, start.left, start.width, width),
        top: place(ey, start.top, start.height, height),
        width,
        height,
        angle: start.angle,
    };
    match ratio {
        None => {
            let across = limit(start, &of_size(width, start.height), picture);
            let both = Crop {
                top: place(ey, start.top, start.height, height),
                height,
                ..across
            };
            limit(&across, &both, picture)
        }
        Some(ratio) => {
            let width = match (ex, ey) {
                (_, 0.0) => width,
                (0.0, _) => height * ratio,
                _ => width.max(height * ratio),
            };
            limit(start, &of_size(width, width / ratio), picture)
        }
    }
}

impl Tool {
    pub fn new(item: ItemId, crop: Option<Crop>) -> Self {
        let crop = crop.unwrap_or_else(|| dot(0.0, 0.0, 0.0));
        Self {
            item,
            picture: Size::default(),
            crop,
            wish: crop,
            ratio: 0,
            held: None,
            over: None,
            view: None,
        }
    }

    /// Takes over the size of the picture on screen.
    pub fn follow(&mut self, picture: Size, view: ViewTransform) {
        if picture != self.picture {
            let is_new = self.picture.is_empty();
            self.picture = picture;
            if !is_new || self.crop.width == 0.0 || !self.crop.is_inside(picture) {
                self.crop = Crop::all(picture);
                self.wish = self.crop;
                self.held = None;
            }
        }
        self.view = Some(view);
    }

    pub fn turned(&mut self, turn: Orientation) {
        self.crop = self.crop.turned(turn);
        self.wish = self.wish.turned(turn);
        self.picture = turn.apply(self.picture);
        self.held = None;
    }

    pub fn is_all(&self) -> bool {
        self.crop.angle == 0.0 && self.crop.size() == self.picture
    }

    fn ratio(&self) -> Option<f64> {
        let (width, height) = (self.picture.width.max(1), self.picture.height.max(1));
        let own = f64::from(width) / f64::from(height);
        if self.ratio == 1 {
            return Some(own);
        }
        let ratio = RATIOS.get(self.ratio).copied().flatten()?;
        // 4:3 is 3:4 in a high picture.
        Some(if own < 1.0 { 1.0 / ratio } else { ratio })
    }

    /// The largest frame of this shape around the middle of the present one.
    pub fn set_ratio(&mut self, index: usize) {
        self.ratio = index.min(RATIOS.len() - 1);
        let Some(ratio) = self.ratio() else { return };
        let crop = &self.crop;
        let (x, y) = (crop.left + crop.width / 2.0, crop.top + crop.height / 2.0);
        // Wider and higher than any part of the picture.
        let most = f64::from(self.picture.width) + f64::from(self.picture.height);
        let (width, height) = (most * ratio.max(1.0), most * ratio.max(1.0) / ratio);
        let whole = Crop {
            left: x - width / 2.0,
            top: y - height / 2.0,
            width,
            height,
            angle: crop.angle,
        };
        self.crop = limit(&dot(x, y, crop.angle), &whole, self.picture);
        self.wish = self.crop;
    }

    /// The frame gets smaller when a corner would lie outside, and larger again after that.
    pub fn set_angle(&mut self, degrees: f64) {
        let angle = degrees.clamp(-MOST_ANGLE, MOST_ANGLE).to_radians();
        let wish = Crop { angle, ..self.wish };
        self.crop = limit(&dot(0.0, 0.0, angle), &wish, self.picture);
    }

    /// Physical pixels of the window.
    fn frame(&self, view: &ViewTransform) -> [f64; 4] {
        let crop = &self.crop;
        let x = view.centre.x + crop.left * view.zoom;
        let y = view.centre.y + crop.top * view.zoom;
        [
            x,
            y,
            x + crop.width * view.zoom,
            y + crop.height * view.zoom,
        ]
    }

    /// What a press at this point takes. `None` outside of the frame.
    fn edges_at(&self, view: &ViewTransform, at: [f64; 2], scale: f64) -> Option<[f64; 2]> {
        let [left, top, right, bottom] = self.frame(view);
        let near = NEAR * scale;
        let edge = |at: f64, first: f64, last: f64| {
            if at < first - near || at > last + near {
                None
            } else if (at - last).abs() <= near && (at - last).abs() <= (at - first).abs() {
                Some(1.0)
            } else if (at - first).abs() <= near {
                Some(-1.0)
            } else {
                Some(0.0)
            }
        };
        Some([edge(at[0], left, right)?, edge(at[1], top, bottom)?])
    }

    /// Says what a press would take.
    pub fn cursor(&self) -> CursorIcon {
        match self.held.map(|held| held.edges).or(self.over) {
            None => CursorIcon::Default,
            Some([0.0, 0.0]) => CursorIcon::Move,
            Some([_, 0.0]) => CursorIcon::ResizeHorizontal,
            Some([0.0, _]) => CursorIcon::ResizeVertical,
            Some([x, y]) if x == y => CursorIcon::ResizeNwSe,
            Some(_) => CursorIcon::ResizeNeSw,
        }
    }

    pub fn pointer(&mut self, event: &PointerEvent, cx: &mut ViewCx<'_>) -> Handled {
        let Some(view) = self.view else {
            return Handled::Yes;
        };
        match event.kind {
            // The picture under the frame can still get larger.
            PointerKind::Scroll { .. } | PointerKind::Pinch { .. } => return Handled::No,
            PointerKind::Move | PointerKind::Leave => {
                let at = event.position.map(f64::from);
                let is_here = event.kind == PointerKind::Move;
                let over = self.edges_at(&view, at, cx.scale.into());
                let over = over.filter(|_| is_here);
                if over != self.over {
                    self.over = over;
                    *cx.dirty |= Dirty::CHROME;
                }
            }
            PointerKind::DragStart(MouseButton::Left) => {
                let at = event.position.map(f64::from);
                self.held = self.edges_at(&view, at, cx.scale.into()).map(|edges| Held {
                    edges,
                    start: self.crop,
                    moved: [0.0; 2],
                });
            }
            PointerKind::Drag {
                button: MouseButton::Left,
                delta,
            } => {
                let ratio = self.ratio();
                if let Some(held) = &mut self.held {
                    for (moved, delta) in held.moved.iter_mut().zip(delta) {
                        *moved += f64::from(delta) / view.zoom;
                    }
                    self.crop = dragged(held, ratio, self.picture);
                    self.wish = self.crop;
                    *cx.dirty |= Dirty::CHROME;
                }
            }
            PointerKind::DragEnd(MouseButton::Left) => self.held = None,
            PointerKind::DoubleClick(MouseButton::Left) => {
                cx.commands.push(Command::new("edit.apply"));
            }
            _ => {}
        }
        Handled::Yes
    }
}

/// The parts of `area` around `frame`.
fn around(area: egui::Rect, frame: egui::Rect) -> [egui::Rect; 4] {
    let frame = frame.intersect(area);
    let part =
        |left, top, right, bottom| egui::Rect::from_min_max(pos2(left, top), pos2(right, bottom));
    [
        part(area.left(), area.top(), area.right(), frame.top()),
        part(area.left(), frame.bottom(), area.right(), area.bottom()),
        part(area.left(), frame.top(), frame.left(), frame.bottom()),
        part(frame.right(), frame.top(), area.right(), frame.bottom()),
    ]
}

fn frame_of(crop: &Crop, view: &ViewTransform, scale: f32) -> egui::Rect {
    let min = pos2(
        (view.centre.x + crop.left * view.zoom) as f32,
        (view.centre.y + crop.top * view.zoom) as f32,
    );
    let size = vec2(
        (crop.width * view.zoom) as f32,
        (crop.height * view.zoom) as f32,
    );
    egui::Rect::from_min_size(pos2(min.x / scale, min.y / scale), size / scale)
}

/// Hides what was cut away and is not saved yet.
pub(super) fn cover(painter: &Painter, crop: &Crop, view: &ViewTransform, scale: f32, by: Color32) {
    let area = painter.clip_rect();
    let frame = frame_of(crop, view, scale);
    for part in around(area, frame) {
        if part.is_positive() {
            painter.rect_filled(part, 0.0, by);
        }
    }
}

fn command(arg: String) -> Command {
    Command {
        arg: Some(arg.into()),
        ..Command::new("edit.crop")
    }
}

pub(super) fn draw(painter: &Painter, tool: &Tool, scale: f32) {
    let Some(view) = &tool.view else { return };
    let frame = frame_of(&tool.crop, view, scale);
    cover(
        painter,
        &tool.crop,
        view,
        scale,
        Color32::from_black_alpha(150),
    );

    let line = Stroke::new(1.0, Color32::from_white_alpha(110));
    // More lines while the picture is not straight, to compare a horizon with.
    let parts = if tool.crop.angle == 0.0 { 3 } else { 9 };
    for index in 1..parts {
        let part = index as f32 / parts as f32;
        painter.vline(frame.left() + frame.width() * part, frame.y_range(), line);
        painter.hline(frame.x_range(), frame.top() + frame.height() * part, line);
    }
    let edge = Stroke::new(1.5, Color32::WHITE);
    painter.rect_stroke(frame, 0.0, edge, StrokeKind::Outside);
    for x in [0.0, 0.5, 1.0] {
        for y in [0.0, 0.5, 1.0] {
            if (x, y) != (0.5, 0.5) {
                let at: Pos2 = frame.min + vec2(frame.width() * x, frame.height() * y);
                let handle = egui::Rect::from_center_size(at, vec2(9.0, 9.0));
                let dark = Stroke::new(1.0, Color32::from_black_alpha(160));
                painter.rect(handle, 2.0, Color32::WHITE, dark, StrokeKind::Outside);
            }
        }
    }
}

/// The shapes, the slider and the size.
pub(super) fn show(ui: &Ui, area: egui::Rect, tool: &Tool, out: &mut ScreenOut) {
    egui::Area::new(Id::unique("crop tool"))
        .order(Order::Middle)
        .pivot(Align2::CENTER_TOP)
        .fixed_pos(area.center_top() + vec2(0.0, space::S12))
        .constrain_to(area)
        .fade_in(false)
        .show(ui.ctx(), |ui| {
            // The area remembers its width, and the next text may be longer.
            ui.set_max_width(area.width());
            plate(ui, space::S8, |ui| {
                ui.horizontal(|ui| {
                    let (free, own) = (t!("edit-ratio-free"), t!("edit-ratio-original"));
                    let names = [&*free, &*own, "1:1", "4:3", "3:2", "16:9"];
                    let shape = t!("edit-ratio");
                    if let Some(ratio) = Segments::new(&shape, &names, tool.ratio).show(ui).value {
                        out.commands.push(command(format!("ratio {ratio}")));
                    }
                    ui.add_space(space::S8);
                    let name = t!("edit-angle");
                    let angle = (tool.crop.angle.to_degrees() * 10.0).round() / 10.0;
                    let slider = Slider::new(&name, angle, -MOST_ANGLE..=MOST_ANGLE, 0.1);
                    if let Some(angle) = slider.unit("\u{B0}").show(ui).value {
                        out.commands.push(command(format!("angle {angle}")));
                    }
                    ui.add_space(space::S8);
                    let size = tool.crop.size();
                    let size = format!("{} \u{D7} {}", size.width, size.height);
                    ui.add(Text::new(&size).style(TextStyle::Figure));
                    ui.add_space(space::S8);
                    if ui.add(Button::new(&t!("edit-cancel"))).clicked() {
                        out.commands.push(Command::new("edit.crop"));
                    }
                    let apply = t!("cmd-edit-apply");
                    let apply = Button::new(&apply).kind(ControlKind::Primary);
                    if ui.add(apply).clicked() {
                        out.commands.push(Command::new("edit.apply"));
                    }
                });
            });
        });
}

#[cfg(test)]
mod tests {
    use fm_core::SetId;

    use super::*;

    const PICTURE: Size = Size {
        width: 400,
        height: 200,
    };

    fn tool() -> Tool {
        let item = ItemId {
            set: SetId(1),
            slot: 0,
        };
        let mut tool = Tool::new(item, None);
        let window = fm_gpu::Rect::new(0.0, 0.0, 800.0, 600.0);
        tool.follow(
            PICTURE,
            ViewTransform::fit(fm_canvas::FitMode::Actual, PICTURE, window),
        );
        tool
    }

    #[test]
    fn the_frame_never_leaves_the_picture() {
        let mut tool = tool();
        assert!(tool.is_all());
        for degrees in [10.0, 45.0, -30.0] {
            tool.set_angle(degrees);
            assert!(tool.crop.is_inside(PICTURE));
            assert!(tool.crop.width > 50.0, "{:?}", tool.crop);
            for (edges, moved) in [([-1.0, -1.0], [-500.0, -80.0]), ([0.0, 0.0], [90.0, 900.0])] {
                let held = Held {
                    edges,
                    start: tool.crop,
                    moved,
                };
                assert!(dragged(&held, None, PICTURE).is_inside(PICTURE));
                assert!(dragged(&held, Some(1.5), PICTURE).is_inside(PICTURE));
            }
        }
        tool.set_angle(0.0);
        assert!(tool.is_all(), "it gets as large as it was");
    }

    #[test]
    fn the_pointer_says_what_a_press_takes() {
        let mut tool = tool();
        let view = tool.view.unwrap();
        let [left, top, right, bottom] = tool.frame(&view);
        let middle = [(left + right) / 2.0, (top + bottom) / 2.0];
        for (at, icon) in [
            ([left, top], CursorIcon::ResizeNwSe),
            ([right, top], CursorIcon::ResizeNeSw),
            ([right, middle[1]], CursorIcon::ResizeHorizontal),
            ([middle[0], bottom], CursorIcon::ResizeVertical),
            (middle, CursorIcon::Move),
            ([left - 100.0, top], CursorIcon::Default),
        ] {
            tool.over = tool.edges_at(&view, at, 1.0);
            assert_eq!(tool.cursor(), icon, "{at:?}");
        }
    }

    #[test]
    fn a_shape_is_kept_while_a_corner_moves() {
        let mut tool = tool();
        tool.set_ratio(2);
        assert_eq!(tool.crop.size(), Size::new(200, 200));
        let held = Held {
            edges: [1.0, 1.0],
            start: tool.crop,
            moved: [-50.0, -80.0],
        };
        let smaller = dragged(&held, tool.ratio(), PICTURE);
        assert_eq!(smaller.size(), Size::new(150, 150));
        assert_eq!((smaller.left, smaller.top), (tool.crop.left, tool.crop.top));
    }
}
