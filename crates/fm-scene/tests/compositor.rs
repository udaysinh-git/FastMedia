//! The final pass on WARP, lavapipe and Metal.
//!
//! `reference/make.py` computes the pictures of `flight-*` and `text-over-picture` on the CPU from
//! the same numbers, without wgpu.

// The setting in clippy.toml covers only the test functions themselves.
#![allow(clippy::unwrap_used)]

use std::cell::Cell;
use std::sync::Arc;

use fm_core::{
    Cancel, Orientation, Size, SourceKey, SurfaceKey, SurfaceStage, TextureAlpha, TextureClass,
    TextureDesc, UploadFormat, Uploader,
};
use fm_gpu::{
    DisplayTransform, GpuContext, PoolHooks, Rect, SDR_FORMAT, SRGB_TO_REC2020, ShaderLibrary,
    TexturePool, wgpu,
};
use fm_gpu_test::{Image, Limit, assert_reference, compare, headless, render};
use fm_scene::{
    Compositor, DrawCx, Filter, FrameCx, Layer, Media, MediaQuad, MediaSurface, Next, Pane,
    RoundedClip, Scene, SurfaceFrame, SurfaceStore,
};

const SIZE: [u32; 2] = [160, 100];
const CANVAS: [u8; 3] = [20, 22, 26];
const BROWSER: [u8; 3] = [60, 90, 40];

/// Coverage of "Fm" in tenths, `a` is full. One character is 3 x 3 pixels.
const TEXT: [&str; 7] = [
    "aaaaa.......",
    "a...........",
    "a.....a5a5a.",
    "aaaa..a.a.a.",
    "a.....a.a.a.",
    "a.....a.a.a.",
    "a.....a.a.a.",
];

struct Setup {
    gpu: GpuContext,
    pool: Arc<TexturePool>,
    compositor: Compositor,
}

fn setup() -> Option<Setup> {
    let gpu = headless()?;
    let hooks = PoolHooks {
        wake: Arc::new(|| {}),
        evicted: Arc::new(|_| {}),
    };
    let mut library = ShaderLibrary::new();
    fm_scene::add_shaders(&mut library);
    let mut compositor = Compositor::new(&gpu, &library, SDR_FORMAT).unwrap();
    assert!(compositor.resize(&gpu, SIZE));
    assert!(!compositor.resize(&gpu, SIZE));
    let pool = TexturePool::new(&gpu, hooks);
    Some(Setup {
        gpu,
        pool,
        compositor,
    })
}

impl Setup {
    /// Sends a picture the way a decoder does.
    fn frame(&self, id: u8, image: &Image, alpha: TextureAlpha) -> SurfaceFrame {
        let key = SurfaceKey {
            source: SourceKey([id; 16]),
            page: 0,
            stage: SurfaceStage::Full,
        };
        let desc = TextureDesc {
            key,
            size: Size::new(image.width, image.height),
            format: UploadFormat::Rgba8Srgb,
            alpha,
            to_working: SRGB_TO_REC2020,
            mips: true,
            class: TextureClass::Pinned,
        };
        let mut lease = self.pool.begin(&desc).unwrap();
        lease.write(0, image.bytes(), &Cancel::new()).unwrap();
        lease.finish().unwrap();
        self.submit(|setup, encoder| {
            setup.pool.record(&setup.gpu, encoder, u64::MAX);
        });
        self.pool.submitted(&self.gpu);
        self.pool.frame(&key).expect("the picture is complete")
    }

    fn submit(&self, record: impl FnOnce(&Self, &mut wgpu::CommandEncoder)) {
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        record(self, &mut encoder);
        self.gpu.queue.submit([encoder.finish()]);
    }

    fn render(&mut self, display: &DisplayTransform, scene: &Scene<'_>) -> Image {
        let Self {
            gpu, compositor, ..
        } = self;
        render(gpu, SIZE, SDR_FORMAT, |target| {
            let mut encoder = gpu.device.create_command_encoder(&Default::default());
            compositor.render(gpu, &mut encoder, target, display, scene);
            gpu.queue.submit([encoder.finish()]);
        })
    }

    /// Clears a layer and draws `TEXT` at `origin`, blended as egui does it.
    fn paint(&mut self, layer: Layer, clear: [f64; 4], origin: [u32; 2]) {
        let target = self.compositor.layer(&self.gpu, layer).unwrap();
        let cells: Vec<String> = TEXT
            .iter()
            .flat_map(|row| row.chars())
            .map(|c| format!("{:?}", f64::from(c.to_digit(11).unwrap_or(0)) / 10.0))
            .collect();
        let source = format!(
            "const CELLS = array<f32, {}>({});
            @vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {{
                return vec4(f32(i & 1u) * 4.0 - 1.0, f32(i >> 1u) * 4.0 - 1.0, 0.0, 1.0);
            }}
            @fragment fn fs(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {{
                var cells = CELLS;
                let cell = (vec2<i32>(at.xy) - vec2({}, {})) / 3;
                if at.x < {}.0 || at.y < {}.0 || cell.x >= 12 || cell.y >= 7 {{ discard; }}
                return vec4(cells[cell.y * 12 + cell.x]);
            }}",
            cells.len(),
            cells.join(", "),
            origin[0],
            origin[1],
            origin[0],
            origin[1],
        );
        let device = &self.gpu.device;
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("text"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("text"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: Compositor::LAYER_FORMAT,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        self.submit(|_, encoder| {
            let [r, g, b, a] = clear;
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color { r, g, b, a }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&pipeline);
            pass.draw(0..3, 0..1);
        });
    }
}

fn opaque([r, g, b]: [u8; 3]) -> [f64; 4] {
    let part = |c: u8| f64::from(c) / 255.0;
    [part(r), part(g), part(b), 1.0]
}

fn scene(media: Media<'_>) -> Scene<'_> {
    Scene {
        canvas: CANVAS,
        browser: false,
        scrim: 0.0,
        media,
        chrome: false,
    }
}

/// Smooth, so that the precision of the hardware filter does not matter much.
fn picture(width: u32, height: u32) -> Image {
    Image::from_fn(width, height, |x, y| {
        let blue = (x + y) * 160 / (width + height) + 40;
        [
            (40 + x * 200 / width) as u8,
            (30 + y * 200 / height) as u8,
            blue as u8,
            255,
        ]
    })
}

/// The check of task B1.
#[test]
fn text_lies_over_the_picture() {
    let Some(mut setup) = setup() else { return };
    setup.paint(Layer::Browser, opaque(BROWSER), [4, 4]);
    setup.paint(Layer::Chrome, [0.0; 4], [60, 40]);
    let frame = setup.frame(1, &picture(100, 60), TextureAlpha::Opaque);
    let quad = MediaQuad {
        filter: Filter::Exact,
        opacity: 0.9,
        ..MediaQuad::new(frame, Rect::new(30.0, 20.0, 100.0, 60.0))
    };
    let image = setup.render(
        &DisplayTransform::SRGB,
        &Scene {
            browser: true,
            scrim: 0.5,
            chrome: true,
            ..scene(Media::Flight(&quad))
        },
    );
    let folder = env!("CARGO_MANIFEST_DIR");
    assert_reference(
        &setup.gpu,
        folder,
        "text-over-picture",
        &image,
        Limit::Steps(1),
    );
}

/// The check of task B2: a square cell grows into the viewer and fades to the sharp picture.
#[test]
fn a_flight_matches_at_five_positions() {
    let Some(mut setup) = setup() else { return };
    setup.paint(Layer::Browser, opaque(BROWSER), [4, 4]);
    let small = setup.frame(1, &picture(36, 24), TextureAlpha::Opaque);
    let full = setup.frame(2, &picture(90, 60), TextureAlpha::Opaque);
    for position in 0..5 {
        let t = position as f32 / 4.0;
        let between = |from: f32, to: f32| from + (to - from) * t;
        let dst = Rect::new(
            between(10.25, 20.0),
            between(60.0, 10.0),
            between(30.0, 120.0),
            between(30.0, 80.0),
        );
        let quad = MediaQuad {
            next: Some((full.clone(), t)),
            src: Rect::new(between(1.0 / 6.0, 0.0), 0.0, between(2.0 / 3.0, 1.0), 1.0),
            clip: RoundedClip {
                rect: dst,
                radius: between(8.0, 0.0),
            },
            opacity: between(0.8, 1.0),
            ..MediaQuad::new(small.clone(), dst)
        };
        let image = setup.render(
            &DisplayTransform::SRGB,
            &Scene {
                browser: true,
                scrim: t,
                ..scene(Media::Flight(&quad))
            },
        );
        assert_reference(
            &setup.gpu,
            env!("CARGO_MANIFEST_DIR"),
            &format!("flight-{position}"),
            &image,
            Limit::Steps(3),
        );
    }
}

#[test]
fn every_orientation_and_a_crop_show_the_right_texels() {
    let Some(mut setup) = setup() else { return };
    let (w, h) = (24, 16);
    let upright = picture(w, h);
    for exif in 1..=8 {
        let orient = Orientation::from_exif(exif);
        let size = orient.apply(Size::new(w, h));
        let mut stored = Image::from_fn(size.width, size.height, |_, _| [0; 4]);
        for y in 0..h {
            for x in 0..w {
                let centre = [(x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32];
                let [u, v] = orient.to_stored(centre);
                let at =
                    (v * size.height as f32) as u32 * size.width + (u * size.width as f32) as u32;
                stored.pixels[at as usize] = upright.pixel(x, y);
            }
        }
        let frame = setup.frame(exif as u8, &stored, TextureAlpha::Opaque);
        for filter in [Filter::Exact, Filter::Smooth, Filter::Nearest] {
            let quad = MediaQuad {
                orient,
                filter,
                // The lower right quarter.
                src: Rect::new(0.5, 0.5, 0.5, 0.5),
                ..MediaQuad::new(frame.clone(), Rect::new(7.0, 5.0, 12.0, 8.0))
            };
            let image = setup.render(&DisplayTransform::SRGB, &scene(Media::Flight(&quad)));
            let expected = Image::from_fn(SIZE[0], SIZE[1], |x, y| {
                if (7..19).contains(&x) && (5..13).contains(&y) {
                    upright.pixel(x - 7 + 12, y - 5 + 8)
                } else {
                    [CANVAS[0], CANVAS[1], CANVAS[2], 255]
                }
            });
            compare(&image, &expected, Limit::Steps(1))
                .unwrap_or_else(|error| panic!("orientation {exif}, {filter:?}: {error}"));
        }
    }
}

#[test]
fn reduced_and_enlarged_pixels_are_mixed_in_linear_light() {
    let Some(mut setup) = setup() else { return };
    let checker = Image::from_fn(2, 2, |x, y| {
        let c = if (x + y) % 2 == 0 { 255 } else { 0 };
        [c, c, c, 255]
    });
    let frame = setup.frame(1, &checker, TextureAlpha::Opaque);
    let reduced = MediaQuad::new(frame.clone(), Rect::new(0.0, 0.0, 1.0, 1.0));
    let image = setup.render(&DisplayTransform::SRGB, &scene(Media::Flight(&reduced)));
    assert!(
        image.pixel(0, 0)[0].abs_diff(188) <= 1,
        "{:?}",
        image.pixel(0, 0)
    );

    // 2.5 pixels per texel: whole texels, and one pixel that shares two.
    let nearest = MediaQuad {
        filter: Filter::Nearest,
        ..MediaQuad::new(frame, Rect::new(0.0, 0.0, 5.0, 5.0))
    };
    let image = setup.render(&DisplayTransform::SRGB, &scene(Media::Flight(&nearest)));
    let row = [0, 1, 2, 3, 4].map(|x| image.pixel(x, 0)[0]);
    assert_eq!((row[0], row[1], row[3], row[4]), (255, 255, 0, 0));
    assert!(row[2].abs_diff(188) <= 2, "{row:?}");
}

#[test]
fn transparency_uses_the_premultiplied_colour() {
    let Some(mut setup) = setup() else { return };
    // White at half coverage: 188 is one half in linear light.
    let half = Image::from_fn(4, 4, |_, _| [188, 188, 188, 128]);
    let frame = setup.frame(1, &half, TextureAlpha::Premultiplied);
    let quad = MediaQuad::new(frame, Rect::new(0.0, 0.0, 4.0, 4.0));
    let black = Scene {
        canvas: [0; 3],
        ..scene(Media::Flight(&quad))
    };
    let image = setup.render(&DisplayTransform::SRGB, &black);
    // The target blends encoded values, as egui does.
    assert!(
        image.pixel(1, 1)[0].abs_diff(128) <= 1,
        "{:?}",
        image.pixel(1, 1)
    );
}

#[test]
fn frames_of_a_lost_device_and_released_layers_are_left_out() {
    let Some(mut setup) = setup() else { return };
    setup.paint(Layer::Chrome, opaque([255; 3]), [0, 0]);
    setup.compositor.release(Layer::Chrome);
    let mut frame = setup.frame(1, &picture(8, 8), TextureAlpha::Opaque);
    frame.generation += 1;
    let quad = MediaQuad::new(frame, Rect::new(0.0, 0.0, 160.0, 100.0));
    let image = setup.render(
        &DisplayTransform::SRGB,
        &Scene {
            chrome: true,
            ..scene(Media::Flight(&quad))
        },
    );
    let [r, g, b] = CANVAS;
    assert!(image.pixels.iter().all(|p| *p == [r, g, b, 255]));
}

#[test]
fn layers_are_converted_for_a_wide_gamut_display() {
    let Some(mut setup) = setup() else { return };
    setup.paint(Layer::Browser, opaque([255, 0, 0]), [100, 0]);
    let image = setup.render(
        &DisplayTransform::DISPLAY_P3,
        &Scene {
            browser: true,
            ..scene(Media::None)
        },
    );
    // Red of sRGB in the primaries of Display P3.
    let expected = [234, 51, 35, 255];
    let near = |pixel: [u8; 4]| pixel.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 1);
    assert!(near(image.pixel(10, 90)), "{:?}", image.pixel(10, 90));
}

/// Draws nothing and keeps what it was given.
struct Probe(Cell<Option<([u32; 2], f32)>>);

impl MediaSurface for Probe {
    fn prepare(&mut self, _: &mut FrameCx<'_>) -> Next {
        Next::Idle
    }

    fn frame(&self) -> Option<SurfaceFrame> {
        None
    }

    fn draw(&self, _: &mut wgpu::RenderPass<'_>, cx: &DrawCx<'_>) {
        self.0.set(Some((cx.target, cx.scale)));
    }
}

#[test]
fn panes_get_the_target_and_the_scale() {
    let Some(mut setup) = setup() else { return };
    setup.compositor.set_scale(1.5);
    let [shown, outside] = [(); 2].map(|()| Probe(Cell::new(None)));
    let pane = |x, surface| Pane {
        area: Rect::new(x, 0.0, 80.0, 100.0),
        surface,
    };
    let panes = [pane(0.0, &shown), pane(200.0, &outside)];
    setup.render(&DisplayTransform::SRGB, &scene(Media::Surfaces(&panes)));
    assert_eq!(shown.0.get(), Some((SIZE, 1.5)));
    assert_eq!(outside.0.get(), None);
}
