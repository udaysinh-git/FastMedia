use egui::{Area, Color32, Event, Id, Modifiers, PointerButton, Pos2, Rect, Sense, Ui, pos2, vec2};
use fm_gpu::{DisplayTransform, SDR_FORMAT, ShaderLibrary};
use fm_gpu_test::{Image, headless, render};
use fm_scene::{Media, MediaSurface, Pane, Scene};
use fm_ui::theme::ThemeKind;
use fm_ui::widgets::{Menu, MenuEntry};

use super::media_slot::media_slot;
use super::*;

const SIZE: [u32; 2] = [200, 160];
const CANVAS: [u8; 3] = [24; 3];

const BROWSER: Color32 = Color32::RED;
const BEHIND: Color32 = Color32::ORANGE;
const PANEL: Color32 = Color32::GREEN;
const MENU: Color32 = Color32::BLUE;
const TOOLTIP: Color32 = Color32::YELLOW;

fn host() -> EguiHost {
    EguiHost::new(prepare(&Theme::new(ThemeKind::Dark)))
}

fn input(events: Vec<Event>) -> RawInput {
    let [width, height] = SIZE.map(|side| side as f32);
    RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, height))),
        events,
        ..Default::default()
    }
}

/// Runs passes, one second apart, until the areas have faded in and egui is at rest.
fn settle(host: &mut EguiHost, mut show: impl FnMut(&mut Ui)) {
    for _ in 0..30 {
        let input = RawInput {
            time: Some(host.ctx().input(|input| input.time) + 1.0),
            ..input(Vec::new())
        };
        if host.run(input, &mut show).again.is_none() {
            return;
        }
    }
    panic!("no rest, because of {:?}", host.ctx().repaint_causes());
}

fn block(ui: &mut Ui, at: Pos2, color: Color32) {
    let rect = Rect::from_min_size(at, vec2(20.0, 20.0));
    ui.allocate_rect(rect, Sense::click());
    ui.painter().rect_filled(rect, 0.0, color);
}

#[test]
fn two_clicks_within_the_time_of_the_system_are_a_double_click() {
    let mut host = host();
    host.set_double_click(Duration::from_millis(500));
    let at = pos2(30.0, 30.0);
    let mut doubles = |time: f64| {
        let button = |pressed| Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let input = RawInput {
            time: Some(time),
            ..input(vec![Event::PointerMoved(at), button(true), button(false)])
        };
        let mut found = false;
        host.run(input, |ui| {
            let rect = Rect::from_min_size(Pos2::ZERO, vec2(60.0, 60.0));
            found |= ui.allocate_rect(rect, Sense::click()).double_clicked();
        });
        found
    };
    // egui knows the area from the pass before.
    doubles(1.0);
    assert!(!doubles(10.0));
    assert!(doubles(10.45));
    assert!(!doubles(20.0));
    assert!(!doubles(20.55));
}

/// The router asks between two passes who gets the next click, and a slow frame may keep the next pass
/// away for long.
#[test]
fn a_closed_menu_takes_no_more_clicks() {
    let mut host = host();
    let mut open = true;
    let entries = [MenuEntry::item((), "Copy")];
    let mut menu = |ui: &mut Ui| {
        if open {
            let id = Id::unique("menu");
            Menu::at(ui, id, pos2(20.0, 20.0), &mut open).show(&entries);
        }
    };
    settle(&mut host, &mut menu);
    assert!(host.is_active());
    let outside = pos2(190.0, 150.0);
    for pressed in [true, false] {
        let button = Event::PointerButton {
            pos: outside,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let time = host.ctx().input(|input| input.time) + 0.1;
        let input = RawInput {
            time: Some(time),
            ..input(vec![Event::PointerMoved(outside), button])
        };
        host.run(input, &mut menu);
    }
    assert!(!host.is_active());
    assert!(!host.covers(pos2(30.0, 30.0), false));
}

/// Areas in the reverse of their order on the screen.
fn page(ui: &mut Ui) {
    let area = |order, name: &'static str, at, color| {
        Area::new(Id::unique(name))
            .order(order)
            .fixed_pos(at)
            .show(ui.ctx(), |ui| block(ui, at, color));
    };
    area(Order::Tooltip, "tooltip", pos2(150.0, 10.0), TOOLTIP);
    area(Order::Foreground, "menu", pos2(110.0, 10.0), MENU);
    area(Order::Middle, "panel", pos2(70.0, 10.0), PANEL);
    area(Order::Background, "behind", pos2(40.0, 10.0), BEHIND);
    block(ui, pos2(10.0, 10.0), BROWSER);
}

/// Colours of the filled rectangles in the order in which they are drawn.
fn fills(shapes: &[ClippedShape]) -> Vec<Color32> {
    let fill = |shape: &ClippedShape| match &shape.shape {
        Shape::Rect(rect) => Some(rect.fill),
        _ => None,
    };
    let known = [BROWSER, BEHIND, PANEL, MENU, TOOLTIP];
    let fills = shapes.iter().filter_map(fill);
    fills.filter(|fill| known.contains(fill)).collect()
}

#[test]
fn the_marker_separates_browser_and_chrome() {
    let mut host = host();
    settle(&mut host, page);
    assert_eq!(fills(&host.browser.shapes), [BROWSER, BEHIND]);
    assert_eq!(fills(&host.chrome.shapes), [PANEL, MENU, TOOLTIP]);
    let callbacks = host.browser.shapes.iter().chain(&host.chrome.shapes);
    let is_callback = |shape: &ClippedShape| matches!(shape.shape, Shape::Callback(_));
    assert_eq!(callbacks.filter(|shape| is_callback(shape)).count(), 0);
}

#[test]
fn an_empty_page_has_no_chrome() {
    let mut host = host();
    host.run(input(Vec::new()), |ui| block(ui, pos2(10.0, 10.0), BROWSER));
    assert!(!host.has_chrome());
}

#[test]
fn only_the_layer_that_changes_is_stale() {
    let mut host = host();
    settle(&mut host, page);
    host.browser.stale = false;
    host.chrome.stale = false;
    host.run(input(Vec::new()), page);
    assert!(!host.browser.stale && !host.chrome.stale);
    host.run(input(Vec::new()), |ui| {
        page(ui);
        let layer = LayerId::new(Order::Tooltip, Id::unique("more"));
        let rect = Rect::from_min_size(pos2(5.0, 5.0), vec2(5.0, 5.0));
        ui.ctx().layer_painter(layer).rect_filled(rect, 0.0, MENU);
    });
    assert!(!host.browser.stale && host.chrome.stale);
}

#[test]
fn the_picture_is_no_interface() {
    let mut host = host();
    settle(&mut host, page);
    let panel = pos2(80.0, 20.0);
    let empty = pos2(20.0, 120.0);
    assert!(host.covers(panel, false) && host.covers(panel, true));
    assert!(!host.covers(empty, false) && host.covers(empty, true));
    assert!(!host.is_active());

    let press = Event::PointerButton {
        pos: panel,
        button: PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::NONE,
    };
    host.run(input(vec![Event::PointerMoved(panel)]), page);
    host.run(input(vec![press]), page);
    let (hits, down) = (
        host.ctx().viewport(|viewport| viewport.hits.clone()),
        host.ctx().input(|input| input.pointer.clone()),
    );
    assert!(
        host.is_active(),
        "a drag may leave the panel: {hits:?}, {down:?}"
    );
}

#[test]
fn a_pass_tells_when_the_next_is_due() {
    let mut host = host();
    settle(&mut host, page);
    let pass = host.run(input(Vec::new()), |ui| ui.ctx().request_repaint());
    assert_eq!(pass.again, Some(Duration::ZERO));
    // One request gives two passes.
    settle(&mut host, page);
    let later = Duration::from_millis(500);
    let pass = host.run(input(Vec::new()), |ui| {
        ui.ctx().request_repaint_after(later);
    });
    assert!(
        pass.again
            .is_some_and(|after| after <= later && !after.is_zero())
    );
}

/// Fills its pane, in the place of a film.
struct Film {
    pipeline: wgpu::RenderPipeline,
}

impl MediaSurface for Film {
    fn prepare(&mut self, _: &mut fm_scene::FrameCx<'_>) -> fm_scene::Next {
        fm_scene::Next::Now
    }

    fn draw(&self, pass: &mut wgpu::RenderPass<'_>, _: &fm_scene::DrawCx<'_>) {
        pass.set_pipeline(&self.pipeline);
        pass.draw(0..3, 0..1);
    }

    fn frame(&self) -> Option<fm_scene::SurfaceFrame> {
        None
    }
}

fn fill(gpu: &GpuContext, format: wgpu::TextureFormat, color: [f32; 3]) -> wgpu::RenderPipeline {
    let [r, g, b] = color;
    let source = format!(
        "@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {{
            return vec4f(f32(i & 1u) * 4.0 - 1.0, f32(i >> 1u) * 4.0 - 1.0, 0.0, 1.0);
        }}
        @fragment fn fs() -> @location(0) vec4f {{ return vec4f({r:?}, {g:?}, {b:?}, 1.0); }}"
    );
    let module = gpu
        .device
        .create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("fill"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
    gpu.device
        .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("fill"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: None,
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: None,
                compilation_options: Default::default(),
                targets: &[Some(format.into())],
            }),
            multiview_mask: None,
            cache: None,
        })
}

struct Rig {
    gpu: GpuContext,
    compositor: Compositor,
    host: EguiHost,
}

impl Rig {
    fn new(gpu: GpuContext) -> Self {
        let mut shaders = ShaderLibrary::new();
        fm_scene::add_shaders(&mut shaders);
        let mut compositor = Compositor::new(&gpu, &shaders, SDR_FORMAT).unwrap();
        compositor.resize(&gpu, SIZE);
        let mut host = host();
        host.attach(&gpu, Renderers::new(&gpu));
        Self {
            gpu,
            compositor,
            host,
        }
    }

    /// A frame without a pass of egui, with a film in the lower half.
    fn frame(&mut self, film: &Film) -> Image {
        let Self {
            gpu,
            compositor,
            host,
        } = self;
        render(gpu, SIZE, SDR_FORMAT, |view| {
            let mut encoder = gpu.device.create_command_encoder(&Default::default());
            let visible = Visible {
                browser: true,
                chrome: true,
            };
            let mut buffers =
                host.paint(gpu, &mut encoder, compositor, SIZE, CANVAS, visible, None);
            let area = fm_gpu::Rect::new(0.0, 80.0, SIZE[0] as f32, 80.0);
            compositor.render(
                gpu,
                &mut encoder,
                view,
                &DisplayTransform::SRGB,
                &Scene {
                    canvas: CANVAS,
                    browser: true,
                    scrim: 0.0,
                    media: Media::Surfaces(&[Pane {
                        area,
                        surface: film,
                    }]),
                    chrome: true,
                },
            );
            buffers.push(encoder.finish());
            gpu.queue.submit(buffers);
        })
    }
}

fn pixel(image: &Image, x: u32, y: u32) -> [u8; 3] {
    let [r, g, b, _] = image.pixels[(y * image.width + x) as usize];
    [r, g, b]
}

fn rgb(color: Color32) -> [u8; 3] {
    [color.r(), color.g(), color.b()]
}

/// A new film frame needs neither a pass of egui nor a new layer.
#[test]
fn a_film_plays_between_the_layers_without_a_pass() {
    let Some(gpu) = headless() else { return };
    let film = |color| Film {
        pipeline: fill(&gpu, SDR_FORMAT, color),
    };
    let films = [film([1.0, 0.0, 1.0]), film([0.0, 1.0, 1.0])];
    let mut rig = Rig::new(gpu.clone());
    let show = |ui: &mut Ui| {
        page(ui);
        block(ui, pos2(10.0, 90.0), BROWSER);
        let at = pos2(70.0, 90.0);
        Area::new(Id::unique("controls"))
            .fixed_pos(at)
            .show(ui.ctx(), |ui| block(ui, at, PANEL));
    };
    settle(&mut rig.host, show);
    let passes = rig.host.ctx().cumulative_pass_nr();
    for (film, color) in films.iter().zip([[255, 0, 255], [0, 255, 255]]) {
        let image = rig.frame(film);
        assert_eq!(pixel(&image, 20, 20), rgb(BROWSER));
        assert_eq!(pixel(&image, 80, 20), rgb(PANEL));
        assert_eq!(pixel(&image, 20, 60), CANVAS);
        assert_eq!(pixel(&image, 20, 100), color, "the film covers the browser");
        assert_eq!(pixel(&image, 80, 100), rgb(PANEL), "but not the chrome");
        assert!(!rig.host.browser.stale && !rig.host.chrome.stale);
    }
    assert_eq!(rig.host.ctx().cumulative_pass_nr(), passes);
}

#[test]
fn a_new_device_and_freed_layers_are_painted_again() {
    let Some(gpu) = headless() else { return };
    let film = Film {
        pipeline: fill(&gpu, SDR_FORMAT, [1.0; 3]),
    };
    let mut rig = Rig::new(gpu.clone());
    settle(&mut rig.host, page);
    let before = rig.frame(&film).pixels;

    let hidden = rig.host.hidden(Visible::default());
    assert!(hidden.browser && hidden.chrome);
    for layer in [Layer::Browser, Layer::Chrome] {
        rig.compositor.release(layer);
        rig.host.released(layer);
    }
    assert!(!rig.host.hidden(Visible::default()).any());
    assert_eq!(rig.frame(&film).pixels, before);

    rig.host.detach();
    settle(&mut rig.host, page);
    rig.host.attach(&gpu, Renderers::new(&gpu));
    assert_eq!(rig.frame(&film).pixels, before);
}

#[test]
fn a_slot_draws_between_the_shapes_of_a_panel() {
    let Some(gpu) = headless() else { return };
    let film = Film {
        pipeline: fill(&gpu, SDR_FORMAT, [0.0; 3]),
    };
    let slot = fill(&gpu, Compositor::LAYER_FORMAT, [1.0, 0.0, 1.0]);
    let mut rig = Rig::new(gpu.clone());
    let show = |ui: &mut Ui| {
        let at = pos2(10.0, 10.0);
        let slot = slot.clone();
        Area::new(Id::unique("strip"))
            .fixed_pos(at)
            .show(ui.ctx(), |ui| {
                let part = |x, side| Rect::from_min_size(pos2(x, 10.0), vec2(side, side));
                ui.allocate_rect(part(10.0, 60.0), Sense::hover());
                ui.painter().rect_filled(part(10.0, 60.0), 0.0, PANEL);
                ui.painter()
                    .add(media_slot(part(20.0, 40.0), move |pass, place| {
                        assert_eq!([place.x, place.width], [20.0, 40.0]);
                        pass.set_pipeline(&slot);
                        pass.draw(0..3, 0..1);
                    }));
                ui.painter().rect_filled(part(30.0, 10.0), 0.0, TOOLTIP);
            });
    };
    settle(&mut rig.host, show);
    let image = rig.frame(&film);
    assert_eq!(pixel(&image, 15, 15), rgb(PANEL));
    assert_eq!(pixel(&image, 55, 45), [255, 0, 255]);
    assert_eq!(pixel(&image, 35, 15), rgb(TOOLTIP));
}

/// While the settings page lies over it, its texture can have been painted at another scale.
#[test]
fn a_covered_browser_is_painted_again_after_the_scale_was_another_one() {
    let mut host = host();
    settle(&mut host, page);
    host.browser.stale = false;
    settle(&mut host, page);
    assert!(!host.browser.stale);
    host.keep_browser = true;
    for zoom in [2.0, 1.0] {
        host.ctx().set_zoom_factor(zoom);
        settle(&mut host, |_| {});
    }
    host.keep_browser = false;
    settle(&mut host, page);
    assert!(host.browser.stale);
}
