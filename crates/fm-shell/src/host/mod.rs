//! egui inside our own frame: one pass, the split at the marker, and painting into the two layers
//! of `fm_scene::Compositor`.

pub mod media_slot;

use std::sync::Arc;
use std::thread;
use std::time::Duration;

use egui::epaint::textures::{TextureOptions, TexturesDelta};
use egui::epaint::{ClippedShape, ImageDelta, Shape};
use egui::{Context, LayerId, Order, PlatformOutput, RawInput, TextureId, ViewportId};
use egui_wgpu::{RendererOptions, ScreenDescriptor};
use fm_gpu::{GpuContext, wgpu};
use fm_scene::{Compositor, Layer};
use fm_ui::text::set_decimal_mark;
use fm_ui::theme::{FontStage, Theme, install_fonts};

/// Stands between the shapes of the browser and those of the chrome. No renderer ever sees it.
struct Marker;

/// Runs egui for one window and keeps its two draw lists. Knows no window, so tests can drive it.
pub struct EguiHost {
    ctx: Context,
    renderers: Option<Renderers>,
    browser: DrawList,
    chrome: DrawList,
    /// Changes of the font texture that the renderers have not seen.
    textures: TexturesDelta,
    pixels_per_point: f32,
    /// The next pass does not draw the browser, whose layer stays as it is.
    pub keep_browser: bool,
    /// Scale or glyphs have changed since the browser was drawn.
    browser_moved: bool,
    /// A menu or another popup was open at the end of the last pass.
    has_popup: bool,
}

/// The part that belongs to one device. Two renderers, since each has one vertex buffer that is
/// filled once per submit. Both hold the font texture.
pub struct Renderers {
    browser: egui_wgpu::Renderer,
    chrome: egui_wgpu::Renderer,
}

#[derive(Default)]
struct DrawList {
    shapes: Vec<ClippedShape>,
    /// The texture of the layer is older than `shapes`.
    stale: bool,
    /// The texture exists.
    kept: bool,
}

/// Paints what lies below the shapes of the browser and clears the layer first.
pub type Below<'a> = &'a mut dyn FnMut(&mut wgpu::CommandEncoder, &wgpu::TextureView);

/// What a pass gives to the window.
pub struct Pass {
    pub platform: PlatformOutput,
    /// egui wants the next pass after this time. `None` until something changes.
    pub again: Option<Duration>,
}

/// Which layers the frame shows.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Visible {
    pub browser: bool,
    pub chrome: bool,
}

impl Renderers {
    /// Compiles the pipelines on two threads. Works on any thread.
    pub fn new(gpu: &GpuContext) -> Self {
        let options = RendererOptions::default();
        let new = || egui_wgpu::Renderer::new(&gpu.device, Compositor::LAYER_FORMAT, options);
        thread::scope(|scope| {
            let browser = scope.spawn(new);
            let chrome = new();
            Self {
                browser: browser.join().unwrap_or_else(|_| new()),
                chrome,
            }
        })
    }
}

/// A context with fonts whose first pass is done, so that the first real one is fast. Works on any
/// thread.
pub fn prepare(theme: &Theme) -> Context {
    if let Some(mark) = fm_platform::decimal_mark() {
        set_decimal_mark(mark);
    }
    let ctx = Context::default();
    install_fonts(&ctx, FontStage::First);
    theme.apply(&ctx);
    ctx.options_mut(|options| {
        // Zoom and quit are commands.
        options.zoom_with_keyboard = false;
        options.quit_shortcuts.clear();
    });
    warm_up(&ctx);
    ctx
}

/// Loads the fonts now and not in the first frame that needs them.
pub fn warm_up(ctx: &Context) {
    let mut output = ctx.run_ui(RawInput::default(), |_| {});
    // `EguiHost::attach` uploads the whole texture.
    output.textures_delta.clear();
}

impl Visible {
    pub fn any(self) -> bool {
        self.browser || self.chrome
    }
}

impl EguiHost {
    pub fn new(ctx: Context) -> Self {
        Self {
            ctx,
            renderers: None,
            browser: DrawList::default(),
            chrome: DrawList::default(),
            textures: TexturesDelta::default(),
            pixels_per_point: 1.0,
            keep_browser: false,
            browser_moved: false,
            has_popup: false,
        }
    }

    /// Calls `wake` when another thread wants a pass, for instance after it has read the fonts of
    /// the system. What a pass itself asks for stands in [`Pass::again`].
    pub fn on_repaint(&self, wake: impl Fn() + Send + Sync + 'static) {
        let own = std::thread::current().id();
        self.ctx.set_request_repaint_callback(move |_| {
            if std::thread::current().id() != own {
                wake();
            }
        });
    }

    /// The longest time between the two clicks of a double click.
    pub fn set_double_click(&self, time: Duration) {
        self.ctx.options_mut(|options| {
            options.input_options.max_double_click_delay = time.as_secs_f64()
        });
    }

    pub fn ctx(&self) -> &Context {
        &self.ctx
    }

    /// Takes the renderers of a new device. egui sends only changes of its font texture, so they
    /// get all of it here.
    pub fn attach(&mut self, gpu: &GpuContext, mut renderers: Renderers) {
        self.textures.clear();
        let font = self.ctx.fonts(|fonts| fonts.image());
        let font = ImageDelta::full(font, TextureOptions::LINEAR);
        for renderer in [&mut renderers.browser, &mut renderers.chrome] {
            renderer.update_texture(&gpu.device, &gpu.queue, TextureId::default(), &font);
        }
        self.renderers = Some(renderers);
        self.invalidate();
    }

    /// The device is gone.
    pub fn detach(&mut self) {
        self.renderers = None;
        self.textures.clear();
    }

    /// Something below the shapes of the browser has changed.
    pub fn repaint_browser(&mut self) {
        self.browser.stale = true;
    }

    /// The layers have lost their contents.
    pub fn invalidate(&mut self) {
        for list in [&mut self.browser, &mut self.chrome] {
            list.stale = true;
            list.kept = false;
        }
    }

    /// The layers that keep a texture although the frame does not show them.
    pub fn hidden(&self, visible: Visible) -> Visible {
        Visible {
            browser: self.browser.kept && !visible.browser,
            chrome: self.chrome.kept && !visible.chrome,
        }
    }

    /// The texture of a layer has been freed.
    pub fn released(&mut self, layer: Layer) {
        let list = match layer {
            Layer::Browser => &mut self.browser,
            Layer::Chrome => &mut self.chrome,
        };
        list.stale = true;
        list.kept = false;
    }

    /// Runs one pass of egui. `show` draws the browser into the given `Ui` and everything else into
    /// areas of order `Middle` or higher. egui may call it twice to correct a layout.
    pub fn run(&mut self, input: RawInput, mut show: impl FnMut(&mut egui::Ui)) -> Pass {
        let mut has_popup = false;
        let mut output = self.ctx.run_ui(input, |ui| {
            show(ui);
            // Between two passes egui answers for the pass before the last one.
            has_popup = ui.ctx().any_popup_open();
            let marker = egui::PaintCallback {
                rect: egui::Rect::NOTHING,
                callback: Arc::new(Marker),
            };
            // egui draws a layer without an area after all areas of its order, so this comes after
            // the background and after the areas behind everything else.
            let last = LayerId::new(Order::Background, egui::Id::unique("layer marker"));
            ui.layer_painter(last).add(marker);
        });
        self.has_popup = has_popup;
        let (browser, chrome) = split(std::mem::take(&mut output.shapes));
        // A new font texture moves the glyphs of shapes that look the same.
        let mut deltas = output.textures_delta.set.values().flatten();
        let moved =
            deltas.any(ImageDelta::is_whole) || self.pixels_per_point != output.pixels_per_point;
        self.pixels_per_point = output.pixels_per_point;
        if self.keep_browser {
            self.browser_moved |= moved;
        } else {
            let moved = moved | std::mem::take(&mut self.browser_moved);
            self.browser.replace(browser, moved);
        }
        self.chrome.replace(chrome, moved);
        if self.renderers.is_some() {
            self.textures
                .append(std::mem::take(&mut output.textures_delta));
        } else {
            output.textures_delta.clear();
        }
        let delay = output.viewport_output.get(&ViewportId::ROOT);
        Pass {
            platform: std::mem::take(&mut output.platform_output),
            again: delay
                .map(|viewport| viewport.repaint_delay)
                .filter(|delay| *delay < Duration::MAX),
        }
    }

    /// Whether the chrome layer has any contents.
    pub fn has_chrome(&self) -> bool {
        !self.chrome.shapes.is_empty()
    }

    /// Whether the interface is at this place, in points. The background layer counts only while
    /// the browser is open, since the picture lies over it otherwise.
    pub fn covers(&self, position: egui::Pos2, browser: bool) -> bool {
        self.ctx
            .layer_id_at(position)
            .is_some_and(|layer| browser || layer.order > Order::Background)
    }

    /// A click elsewhere means something to egui.
    pub fn is_active(&self) -> bool {
        self.ctx.egui_is_using_pointer() || self.ctx.text_edit_focused() || self.has_popup
    }

    /// Paints the visible layers whose contents have changed. The result has to be submitted before
    /// the encoder. `below` paints into the browser layer first.
    #[expect(clippy::too_many_arguments, reason = "one step of a frame")]
    pub fn paint(
        &mut self,
        gpu: &GpuContext,
        encoder: &mut wgpu::CommandEncoder,
        compositor: &mut Compositor,
        size: [u32; 2],
        canvas: [u8; 3],
        visible: Visible,
        mut below: Option<Below<'_>>,
    ) -> Vec<wgpu::CommandBuffer> {
        let mut before = Vec::new();
        for (layer, visible) in [
            (Layer::Browser, visible.browser),
            (Layer::Chrome, visible.chrome),
        ] {
            let list = match layer {
                Layer::Browser => &self.browser,
                Layer::Chrome => &self.chrome,
            };
            if visible
                && list.stale
                && let Some(target) = compositor.layer(gpu, layer)
            {
                let below = below.take_if(|_| layer == Layer::Browser);
                let is_clear = below.is_none();
                if let Some(below) = below {
                    below(encoder, &target);
                }
                let clear = is_clear.then_some(match layer {
                    Layer::Browser => opaque(canvas),
                    Layer::Chrome => wgpu::Color::TRANSPARENT,
                });
                before.extend(self.paint_layer(gpu, encoder, layer, &target, size, clear));
            }
        }
        self.sync_textures(gpu);
        before
    }

    /// Paints one layer into `target`, over what is there or over a colour.
    pub fn paint_layer(
        &mut self,
        gpu: &GpuContext,
        encoder: &mut wgpu::CommandEncoder,
        layer: Layer,
        target: &wgpu::TextureView,
        size: [u32; 2],
        clear: Option<wgpu::Color>,
    ) -> Vec<wgpu::CommandBuffer> {
        self.sync_textures(gpu);
        let Some(renderers) = &mut self.renderers else {
            return Vec::new();
        };
        let (list, renderer) = match layer {
            Layer::Browser => (&mut self.browser, &mut renderers.browser),
            Layer::Chrome => (&mut self.chrome, &mut renderers.chrome),
        };
        list.stale = false;
        list.kept = true;
        let primitives = self
            .ctx
            .tessellate(list.shapes.clone(), self.pixels_per_point);
        let screen = ScreenDescriptor {
            size_in_pixels: size,
            pixels_per_point: self.pixels_per_point,
        };
        let before =
            renderer.update_buffers(&gpu.device, &gpu.queue, encoder, &primitives, &screen);
        let mut pass = encoder
            .begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("egui"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: clear.map_or(wgpu::LoadOp::Load, wgpu::LoadOp::Clear),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            })
            .forget_lifetime();
        renderer.render(&mut pass, &primitives, &screen);
        before
    }

    /// Both renderers get every change, also when only one of them paints.
    fn sync_textures(&mut self, gpu: &GpuContext) {
        let mut textures = std::mem::take(&mut self.textures);
        if let Some(renderers) = &mut self.renderers {
            for renderer in [&mut renderers.browser, &mut renderers.chrome] {
                for (id, deltas) in &textures.set {
                    for delta in deltas {
                        renderer.update_texture(&gpu.device, &gpu.queue, *id, delta);
                    }
                }
                for id in &textures.free {
                    renderer.free_texture(id);
                }
            }
        }
        textures.clear();
    }
}

impl DrawList {
    fn replace(&mut self, mut shapes: Vec<ClippedShape>, moved: bool) {
        shapes.retain(|shape| !matches!(shape.shape, Shape::Noop));
        if moved || self.shapes != shapes {
            self.shapes = shapes;
            self.stale = true;
        }
    }
}

fn opaque(color: [u8; 3]) -> wgpu::Color {
    let [r, g, b] = color.map(|value| f64::from(value) / 255.0);
    wgpu::Color { r, g, b, a: 1.0 }
}

/// Shapes before the marker, and those after it. egui sorts them by the order of their layer.
fn split(mut shapes: Vec<ClippedShape>) -> (Vec<ClippedShape>, Vec<ClippedShape>) {
    let marker = |shape: &ClippedShape| match &shape.shape {
        Shape::Callback(callback) => callback.callback.is::<Marker>(),
        _ => false,
    };
    let Some(at) = shapes.iter().position(marker) else {
        tracing::error!("the marker between the layers is missing");
        return (Vec::new(), shapes);
    };
    let chrome = shapes.split_off(at + 1);
    shapes.pop();
    (shapes, chrome)
}

#[cfg(test)]
mod tests;
