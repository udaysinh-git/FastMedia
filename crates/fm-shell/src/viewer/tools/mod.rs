//! Tools that change a picture: crop, resize, adjust, send. Batch 8. While one is open,
//! `WindowState::layers` has `Layer::Tool`, so Esc closes it.

use std::collections::HashMap;

use egui::{Color32, Context, Id, LayerId, Order, Painter, Ui, pos2, vec2};
use fm_core::{ItemId, Orientation, Size};
use fm_engine::Crop;
use fm_gpu::Rect;

use super::{SyncCx, ViewerState, Wake, canvas_region};
use crate::commands::Contexts;
use crate::media::{Handled, PointerEvent, ViewCx};
use crate::redraw::Dirty;
use crate::screen::{ScreenCx, ScreenOut};
use crate::state::{Layer, WindowState};

mod adjust;
mod crop;
mod draw;
mod resize;
pub(crate) mod save;
mod save_as;
mod send;
mod sound;

/// Its own, in `viewer.parts.tools`.
#[derive(Default)]
pub(crate) struct State {
    /// The frame, while it is open.
    crop: Option<crop::Tool>,
    /// Parts that were chosen and are not saved yet.
    crops: HashMap<ItemId, Crop>,
    save: save::State,
    shown: Option<Shown>,
}

/// What the camera shows for a tool or for a part that is not saved.
#[derive(Clone, Copy, PartialEq)]
struct Shown {
    item: ItemId,
    picture: Size,
    orient: Orientation,
    viewport: Rect,
    /// `None` for all of it, with room for the handles.
    part: Option<Crop>,
    angle: f64,
}

impl State {
    /// Whether the picture can be turned now.
    pub(super) fn may_turn(&self, item: ItemId) -> bool {
        !self.save.is_busy(item)
    }

    /// The user has turned or flipped the picture.
    /// `file` is how its file is stored.
    pub(super) fn turned(
        &mut self,
        item: ItemId,
        turn: Orientation,
        file: Option<(Orientation, fm_core::SourceKey)>,
    ) {
        if let Some((orient, key)) = file {
            self.save.turned(item, orient, key);
        }
        if let Some(tool) = self.crop.as_mut().filter(|tool| tool.item == item) {
            tool.turned(turn);
        }
        if let Some(crop) = self.crops.get_mut(&item) {
            *crop = crop.turned(turn);
        }
    }

    /// The part of a picture that the user has chosen and that is not saved.
    pub(crate) fn part(&self, item: ItemId) -> Option<Crop> {
        let open = self.crop.as_ref().filter(|tool| tool.item == item);
        match open {
            Some(tool) => Some(tool.crop).filter(|_| !tool.is_all()),
            None => self.crops.get(&item).copied(),
        }
    }

    pub(super) fn cursor(&self) -> egui::CursorIcon {
        self.crop
            .as_ref()
            .map_or_else(Default::default, crop::Tool::cursor)
    }

    /// Whether the picture on screen comes from a file that was just saved. Then its changes are
    /// over.
    pub(super) fn is_saved(&mut self, item: ItemId, shown: fm_core::SourceKey) -> bool {
        let is_new = self.save.is_new(item, shown);
        if is_new {
            self.crops.remove(&item);
        }
        is_new
    }
}

/// Opens the frame, or closes it without a change.
pub(crate) fn toggle_crop(window: &mut WindowState) -> bool {
    if window.layers.contains(&Layer::Tool) {
        window.remove_layer(Layer::Tool);
        return true;
    }
    let viewer = &mut window.viewer;
    let Some(item) = viewer.shown.filter(|_| viewer.has_picture()) else {
        return false;
    };
    #[cfg(feature = "video")]
    if viewer.film.kind().is_some() {
        return false;
    }
    let tools = &mut viewer.parts.tools;
    if tools.save.is_busy(item) {
        return false;
    }
    tools.crop = Some(crop::Tool::new(item, tools.crops.get(&item).copied()));
    window.layers.push(Layer::Tool);
    window.dirty |= Dirty::all();
    true
}

/// `ratio 2` and `angle -3.5`. Opens the frame when it is not there.
pub(crate) fn change_crop(window: &mut WindowState, change: &str) -> bool {
    if window.viewer.parts.tools.crop.is_none() && !toggle_crop(window) {
        return false;
    }
    let camera = window.viewer.stage.borrow();
    let (picture, view) = (camera.camera.picture(), camera.camera.view());
    drop(camera);
    let Some(tool) = &mut window.viewer.parts.tools.crop else {
        return false;
    };
    tool.follow(picture, view);
    let done = match change.split_once(' ') {
        Some(("ratio", index)) => index
            .trim()
            .parse()
            .map(|index| tool.set_ratio(index))
            .is_ok(),
        Some(("angle", angle)) => {
            let angle = angle
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|angle| angle.is_finite());
            angle.map(|angle| tool.set_angle(angle)).is_some()
        }
        _ => false,
    };
    window.dirty |= Dirty::MEDIA | Dirty::CHROME;
    done
}

/// Closes the frame and keeps what it shows until the user saves it.
pub(crate) fn apply(window: &mut WindowState) -> bool {
    let tools = &mut window.viewer.parts.tools;
    let Some(tool) = tools.crop.take() else {
        return false;
    };
    if tool.is_all() || tool.picture.is_empty() {
        tools.crops.remove(&tool.item);
    } else {
        tools.crops.insert(tool.item, tool.crop);
    }
    window.remove_layer(Layer::Tool);
    window.dirty |= Dirty::all();
    true
}

/// The picture is as in its file again.
pub(crate) fn discard(window: &mut WindowState) -> bool {
    let viewer = &mut window.viewer;
    let Some(item) = viewer.shown else {
        return false;
    };
    let tools = &mut viewer.parts.tools;
    if tools.save.is_busy(item) {
        return false;
    }
    tools.crop = None;
    tools.save.discard(item);
    let had_crop = tools.crops.remove(&item).is_some();
    let had_turn = viewer.turns.remove(&item).is_some();
    window.remove_layer(Layer::Tool);
    window.dirty |= Dirty::all();
    had_crop || had_turn
}

/// Once per frame, after the camera has the picture.
pub(super) fn follow(window: &mut WindowState, cx: &SyncCx<'_>, wake: &mut Wake) {
    save::follow(window, cx, wake);
    let is_open = window.layers.contains(&Layer::Tool);
    let viewer = &mut window.viewer;
    let item = viewer.shown.filter(|_| viewer.has_picture());
    let tools = &mut viewer.parts.tools;
    if tools
        .crop
        .as_ref()
        .is_some_and(|tool| !is_open || Some(tool.item) != item)
    {
        tools.crop = None;
        window.layers.retain(|layer| *layer != Layer::Tool);
        window.dirty |= Dirty::all();
    }
    let mut stage = viewer.stage.borrow_mut();
    let camera = &mut stage.camera;
    let wanted = item.and_then(|item| {
        let (part, angle) = match (&tools.crop, tools.crops.get(&item)) {
            (Some(tool), _) => (None, tool.crop.angle),
            (None, Some(crop)) => (Some(*crop), crop.angle),
            (None, None) => return None,
        };
        Some(Shown {
            item,
            picture: camera.picture(),
            orient: camera.view().orient,
            viewport: cx.viewport,
            part,
            angle,
        })
    });
    if wanted != tools.shown {
        match &wanted {
            Some(wanted) => {
                let margin = match wanted.part {
                    Some(_) => 0.0,
                    None => crop::MARGIN * cx.scale,
                };
                let part = wanted.part.unwrap_or_else(|| {
                    let (sin, cos) = wanted.angle.sin_cos();
                    let all = Crop::all(wanted.picture);
                    let width = all.width * cos.abs() + all.height * sin.abs();
                    let height = all.width * sin.abs() + all.height * cos.abs();
                    Crop {
                        left: -width / 2.0,
                        top: -height / 2.0,
                        width,
                        height,
                        angle: wanted.angle,
                    }
                });
                let middle = [part.left + part.width / 2.0, part.top + part.height / 2.0];
                camera.show_part(middle, [part.width, part.height], part.angle, margin);
            }
            None => camera.show_all(),
        }
        tools.shown = wanted;
        window.dirty |= Dirty::MEDIA | Dirty::CHROME;
    }
    if let Some(tool) = &mut tools.crop {
        let (picture, view) = (camera.picture(), camera.view());
        if tool.view != Some(view) {
            window.dirty |= Dirty::CHROME;
        }
        tool.follow(picture, view);
    }
}

/// Its keys come before those of the picture.
pub(super) fn contexts(window: &WindowState) -> Contexts {
    if window.layers.contains(&Layer::Tool) {
        Contexts::TOOL
    } else {
        Contexts::empty()
    }
}

/// Asked before the view. Called only while a tool is open.
pub(crate) fn pointer(state: &mut State, event: &PointerEvent, cx: &mut ViewCx<'_>) -> Handled {
    match &mut state.crop {
        Some(tool) => tool.pointer(event, cx),
        None => Handled::No,
    }
}

/// In each pass of egui, over the picture.
pub(super) fn show(ui: &mut Ui, cx: &ScreenCx<'_>, out: &mut ScreenOut) {
    let window = cx.window;
    let viewer: &ViewerState = &window.viewer;
    let Some(item) = viewer.shown.filter(|_| viewer.has_picture()) else {
        return;
    };
    let size = ui.ctx().content_rect().size() * cx.scale;
    let region = canvas_region(window, [size.x, size.y], cx.scale);
    let area = egui::Rect::from_min_size(
        pos2(region.x, region.y) / cx.scale,
        vec2(region.width, region.height) / cx.scale,
    );
    let tools = &viewer.parts.tools;
    if let Some(tool) = &tools.crop {
        over_picture(ui.ctx(), area, |painter| {
            crop::draw(painter, tool, cx.scale)
        });
        crop::show(ui, area, tool, out);
        return;
    }
    if let Some(crop) = tools.crops.get(&item) {
        let [r, g, b] = viewer.options.canvas_color(window.full_screen, cx.theme);
        let color = Color32::from_rgba_premultiplied(r, g, b, 255);
        let view = viewer.stage.borrow().camera.view();
        over_picture(ui.ctx(), area, |painter| {
            crop::cover(painter, crop, &view, cx.scale, color);
        });
    }
    if !(window.full_screen && viewer.look.calm) {
        save::show(ui, area, viewer, out);
    }
}

/// Draws over the picture and under everything else that lies over it.
fn over_picture(ctx: &Context, area: egui::Rect, draw: impl FnOnce(&Painter)) {
    let id = Id::unique("picture tool");
    let own = LayerId::new(Order::Middle, id);
    // A new area comes to the top of its order, so the others have to go there after it. The layers
    // below this order are under the picture.
    let is_new = ctx.memory(|memory| !memory.areas().visible_last_frame(&own));
    let others = is_new.then(|| ctx.memory(|memory| memory.areas().visible_layer_ids()));
    egui::Area::new(id)
        .order(Order::Middle)
        .fixed_pos(area.min)
        .interactable(false)
        .fade_in(false)
        .show(ctx, |ui| draw(&ui.painter().with_clip_rect(area)));
    for other in others.into_iter().flatten() {
        if other.order == Order::Middle && other != own {
            ctx.move_to_top(other);
        }
    }
}
