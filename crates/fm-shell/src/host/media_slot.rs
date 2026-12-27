//! Draws pictures of `fm-scene` between the shapes of an egui panel, for the filmstrip, album
//! covers and the waveform.

use egui::epaint::{PaintCallbackInfo, Shape};
use egui_wgpu::{Callback, CallbackResources, CallbackTrait};
use fm_gpu::{Rect, wgpu};

struct Slot<F>(F);

/// A shape that calls `draw` in its place of the draw list. The pass has one target of
/// `Compositor::LAYER_FORMAT`, takes premultiplied sRGB values and is cut off at the clip
/// rectangle of the panel. `draw` gets the place of the slot in physical pixels of the window, to
/// which the viewport is set.
///
/// `draw` owns what it needs, for instance a `SurfaceFrame` and its pipeline. Its panel is painted
/// again after each pass of egui, since two closures cannot be compared.
pub fn media_slot(
    rect: egui::Rect,
    draw: impl Fn(&mut wgpu::RenderPass<'static>, Rect) + Send + Sync + 'static,
) -> Shape {
    Callback::new_paint_callback(rect, Slot(draw)).into()
}

impl<F: Fn(&mut wgpu::RenderPass<'static>, Rect) + Send + Sync> CallbackTrait for Slot<F> {
    fn paint(
        &self,
        info: PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        _: &CallbackResources,
    ) {
        let place = info.viewport_in_pixels();
        let [x, y, width, height] =
            [place.left_px, place.top_px, place.width_px, place.height_px].map(|side| side as f32);
        (self.0)(pass, Rect::new(x, y, width, height));
    }
}
