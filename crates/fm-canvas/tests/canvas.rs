//! The image canvas on WARP, lavapipe and Metal.
//!
//! `reference/make.py` computes the pictures on the CPU from the same numbers, without wgpu.

// The setting in clippy.toml covers only the test functions themselves.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;
use std::time::Instant;

use fm_canvas::{CanvasPicture, ImageCanvas, ViewTransform};
use fm_color::{ColorSource, Converter, Layout, Output};
use fm_core::{
    Cancel, Orientation, Size, SourceKey, SurfaceKey, SurfaceStage, TextureAlpha, TextureClass,
    TextureDesc, UploadFormat, Uploader,
};
use fm_gpu::{
    DisplayTransform, GpuContext, PoolHooks, Rect, SDR_FORMAT, ShaderLibrary, TexturePool,
};
use fm_gpu_test::{Image, Limit, assert_reference, compare, headless, render};
use fm_scene::{Compositor, FrameCx, Media, MediaSurface, Next, Pane, Scene};
use glam::DVec2;

const SIZE: [u32; 2] = [160, 120];
const VIEWPORT: Rect = Rect::new(0.0, 0.0, 160.0, 120.0);
const CANVAS: [u8; 3] = [20, 22, 26];

struct Setup {
    gpu: GpuContext,
    pool: Arc<TexturePool>,
    compositor: Compositor,
    canvas: ImageCanvas,
}

fn setup() -> Option<Setup> {
    let gpu = headless()?;
    let hooks = PoolHooks {
        wake: Arc::new(|| {}),
        evicted: Arc::new(|_| {}),
    };
    let mut library = ShaderLibrary::new();
    fm_scene::add_shaders(&mut library);
    fm_canvas::add_shaders(&mut library);
    let mut compositor = Compositor::new(&gpu, &library, SDR_FORMAT).unwrap();
    compositor.resize(&gpu, SIZE);
    let canvas = ImageCanvas::new(&gpu, &library, SDR_FORMAT).unwrap();
    let pool = TexturePool::new(&gpu, hooks);
    Some(Setup {
        gpu,
        pool,
        compositor,
        canvas,
    })
}

fn picture(id: u8, stage: SurfaceStage, full_size: Size) -> CanvasPicture {
    CanvasPicture {
        key: SurfaceKey {
            source: SourceKey([id; 16]),
            page: 0,
            stage,
        },
        orientation: Orientation::Normal,
        full_size,
    }
}

impl Setup {
    /// Sends pixels the way a decode thread does.
    fn upload(
        &self,
        key: SurfaceKey,
        size: Size,
        color: ColorSource<'_>,
        layout: Layout,
        has_alpha: bool,
        pixels: &[u8],
    ) {
        let converter = Converter::new(color, layout, has_alpha).unwrap();
        let format = match converter.output() {
            Output::Srgb8 => UploadFormat::Rgba8Srgb,
            Output::LinearF16 if converter.is_hdr() => UploadFormat::Rgba16FloatHdr,
            Output::LinearF16 => UploadFormat::Rgba16Float,
        };
        let mut rows = vec![0; format.row_bytes(size.width) as usize * size.height as usize];
        converter.convert(pixels, &mut rows);
        let desc = TextureDesc {
            key,
            size,
            format,
            alpha: if has_alpha {
                TextureAlpha::Premultiplied
            } else {
                TextureAlpha::Opaque
            },
            to_working: converter.to_working(),
            mips: true,
            class: TextureClass::Pinned,
        };
        let mut lease = self.pool.begin(&desc).unwrap();
        lease.write(0, &rows, &Cancel::new()).unwrap();
        lease.finish().unwrap();
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        self.pool.record(&self.gpu, &mut encoder, u64::MAX);
        self.gpu.queue.submit([encoder.finish()]);
        self.pool.submitted(&self.gpu);
    }

    /// Uploads an sRGB picture and shows it on its own.
    fn show(&mut self, id: u8, image: &Image, has_alpha: bool) {
        let size = Size::new(image.width, image.height);
        let picture = picture(id, SurfaceStage::Full, size);
        let layout = Layout::Rgba8;
        self.upload(
            picture.key,
            size,
            ColorSource::Srgb,
            layout,
            has_alpha,
            image.bytes(),
        );
        self.canvas.set_picture(Some(picture));
    }

    fn draw(&mut self, moving: bool) -> (Image, Next) {
        let Self {
            gpu,
            pool,
            compositor,
            canvas,
        } = self;
        let mut next = Next::Idle;
        let image = render(gpu, SIZE, SDR_FORMAT, |target| {
            let mut encoder = gpu.device.create_command_encoder(&Default::default());
            next = canvas.prepare(&mut FrameCx {
                gpu,
                encoder: &mut encoder,
                textures: &**pool,
                viewport: VIEWPORT,
                scale: 1.0,
                time: Instant::now(),
                moving,
            });
            let panes = [Pane {
                area: VIEWPORT,
                surface: canvas,
            }];
            let scene = Scene {
                canvas: CANVAS,
                browser: false,
                scrim: 0.0,
                media: Media::Surfaces(&panes),
                chrome: false,
            };
            compositor.render(gpu, &mut encoder, target, &DisplayTransform::SRGB, &scene);
            gpu.queue.submit([encoder.finish()]);
        });
        (image, next)
    }
}

/// `texture` in `make.py`, before alpha is multiplied.
fn pattern(width: u32, height: u32, has_alpha: bool) -> Image {
    Image::from_fn(width, height, |x, y| {
        let alpha = if has_alpha { 55 + 200 * x / width } else { 255 };
        let blue = 90 + 60 * ((x / 4 + y / 4) % 2);
        [
            (40 + x * 200 / width) as u8,
            (30 + y * 200 / height) as u8,
            blue as u8,
            alpha as u8,
        ]
    })
}

fn at(centre: [f64; 2], zoom: f64) -> ViewTransform {
    ViewTransform {
        centre: DVec2::from(centre),
        zoom,
        orient: Orientation::Normal,
        straighten: 0.0,
    }
}

/// The check of the plan: 25, 100, 200, 300, 800 and 4800%, at rest, and two views in motion.
#[test]
fn every_zoom_matches_its_reference() {
    let Some(mut setup) = setup() else { return };
    let mut problems = Vec::new();
    for (id, (name, [width, height], zoom, has_alpha, limit)) in [
        ("zoom-25", [480, 320], 0.25, false, 2),
        // Two steps: premultiplied 8 bits round once more. An opaque picture has a test of its own.
        ("zoom-100", [120, 80], 1.0, true, 2),
        ("zoom-200", [60, 40], 2.0, true, 3),
        ("zoom-300", [40, 27], 3.0, true, 3),
        ("zoom-800", [15, 10], 8.0, true, 2),
        ("zoom-4800", [4, 3], 48.0, true, 2),
        ("moving-260", [45, 30], 2.6, false, 3),
        ("moving-530", [22, 15], 5.3, true, 2),
    ]
    .into_iter()
    .enumerate()
    {
        setup.show(id as u8, &pattern(width, height, has_alpha), has_alpha);
        setup.canvas.view = at([80.3, 60.2], zoom);
        let (image, next) = setup.draw(name.starts_with("moving"));
        assert_eq!(next, Next::Idle, "{name}");
        // Every picture is compared before the test ends, so one run shows all that is wrong.
        let check = || {
            let folder = env!("CARGO_MANIFEST_DIR");
            assert_reference(&setup.gpu, folder, name, &image, Limit::Steps(limit));
        };
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(check)).is_err() {
            problems.push(name);
        }
    }
    assert!(problems.is_empty(), "{problems:?} differ, see above");
}

#[test]
fn a_picture_at_100_percent_keeps_its_bytes() {
    let Some(mut setup) = setup() else { return };
    let whole = pattern(SIZE[0], SIZE[1], false);
    setup.show(1, &whole, false);
    setup.canvas.view = at([80.0, 60.0], 1.0);
    let (image, _) = setup.draw(false);
    compare(&image, &whole, Limit::Steps(1)).unwrap();
}

/// The numbers were worked out from the published primaries with numpy.
#[test]
fn patches_in_other_colours_are_within_one_step() {
    let Some(mut setup) = setup() else { return };
    let size = Size::new(16, 16);
    for (id, (stored, expected)) in [
        ([100u8, 150, 200], [83u8, 152, 205]),
        ([180, 140, 90], [188, 138, 81]),
        ([255, 255, 255], [255, 255, 255]),
    ]
    .into_iter()
    .enumerate()
    {
        let [r, g, b] = stored;
        let bytes = [r, g, b, 255].repeat(256);
        let wide: Vec<u8> = { bytes.iter() }
            .flat_map(|v| (u16::from(*v) * 257).to_ne_bytes())
            .collect();
        for (deep, layout, pixels) in [(0, Layout::Rgba8, &bytes), (1, Layout::Rgba16, &wide)] {
            let picture = picture((id * 2 + deep) as u8, SurfaceStage::Full, size);
            let color = ColorSource::DisplayP3;
            setup.upload(picture.key, size, color, layout, false, pixels);
            setup.canvas.set_picture(Some(picture));
            setup.canvas.view = at([80.0, 60.0], 1.0);
            let (image, _) = setup.draw(false);
            for (x, y) in [(72, 52), (80, 60), (87, 67)] {
                let found = image.pixel(x, y);
                let near = found.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 1);
                assert!(
                    near,
                    "{stored:?} as {layout:?} is {found:?}, not {expected:?}"
                );
            }
        }
    }
}

#[test]
fn light_above_white_keeps_its_steps() {
    let Some(mut setup) = setup() else { return };
    let size = Size::new(16, 16);
    let mut last = 200;
    for (id, light) in [1.0_f32, 2.0, 6.0].into_iter().enumerate() {
        let picture = picture(id as u8, SurfaceStage::Full, size);
        let color = ColorSource::Cicp {
            primaries: 1,
            transfer: 8,
            matrix: 0,
            full_range: true,
        };
        let pixels = light.to_ne_bytes().repeat(256);
        setup.upload(picture.key, size, color, Layout::GrayF32, false, &pixels);
        setup.canvas.set_picture(Some(picture));
        setup.canvas.view = at([80.0, 60.0], 1.0);
        let level = setup.draw(false).0.pixel(80, 60)[0];
        assert!(
            level > last && level < 255,
            "{light} is {level} after {last}"
        );
        last = level;
    }
}

#[test]
fn values_between_two_steps_are_dithered() {
    let Some(mut setup) = setup() else { return };
    let size = Size::new(64, 64);
    let picture = picture(1, SurfaceStage::Full, size);
    // Halfway between 128 and 129 of 8 bits.
    let pixels = 33_024u16.to_ne_bytes().repeat(64 * 64);
    let color = ColorSource::Srgb;
    setup.upload(picture.key, size, color, Layout::Gray16, false, &pixels);
    setup.canvas.set_picture(Some(picture));
    setup.canvas.view = at([80.0, 60.0], 1.0);
    let (image, _) = setup.draw(false);
    let mut upper = 0;
    for (x, y) in (48..112).flat_map(|x| (28..92).map(move |y| (x, y))) {
        let level = image.pixel(x, y)[0];
        assert!(level == 128 || level == 129, "({x}, {y}) is {level}");
        upper += u32::from(level == 129);
    }
    assert!((1400..2700).contains(&upper), "{upper} of 4096 are 129");
}

#[test]
fn every_orientation_shows_the_right_texels() {
    let Some(mut setup) = setup() else { return };
    let (w, h) = (24, 16);
    let upright = pattern(w, h, false);
    for exif in 1..=8 {
        let orient = Orientation::from_exif(exif);
        let size = orient.apply(Size::new(w, h));
        let mut stored = Image::from_fn(size.width, size.height, |_, _| [0; 4]);
        for (x, y) in (0..w).flat_map(|x| (0..h).map(move |y| (x, y))) {
            let centre = [(x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32];
            let [u, v] = orient.to_stored(centre);
            let at = (v * size.height as f32) as u32 * size.width + (u * size.width as f32) as u32;
            stored.pixels[at as usize] = upright.pixel(x, y);
        }
        setup.show(exif as u8, &stored, false);
        setup.canvas.set_picture(Some(CanvasPicture {
            orientation: orient,
            full_size: Size::new(w, h),
            ..picture(exif as u8, SurfaceStage::Full, size)
        }));
        for zoom in [1, 6] {
            setup.canvas.view = ViewTransform {
                orient,
                ..at([80.0, 60.0], f64::from(zoom))
            };
            setup.draw(false);
            // The second frame is at rest.
            let (image, _) = setup.draw(false);
            let (left, top) = (80 - 12 * zoom as i32, 60 - 8 * zoom as i32);
            let expected = Image::from_fn(SIZE[0], SIZE[1], |x, y| {
                let (x, y) = (
                    (x as i32 - left) as u32 / zoom,
                    (y as i32 - top) as u32 / zoom,
                );
                if x < w && y < h {
                    upright.pixel(x, y)
                } else {
                    [CANVAS[0], CANVAS[1], CANVAS[2], 255]
                }
            });
            compare(&image, &expected, Limit::Steps(1))
                .unwrap_or_else(|error| panic!("orientation {exif} at {zoom}: {error}"));
        }
    }
}

#[test]
fn the_last_picture_stays_until_the_next_one_arrives() {
    let Some(mut setup) = setup() else { return };
    let plain = |level| Image::from_fn(40, 40, |_, _| [level, level, level, 255]);
    setup.show(1, &plain(100), false);
    setup.canvas.view = at([30.0, 60.0], 1.0);
    let (before, _) = setup.draw(false);
    assert_eq!(before.pixel(30, 60)[0], 100);

    // The new picture has a view of its own, which the old one must not take.
    let size = Size::new(400, 400);
    let mut wanted = picture(2, SurfaceStage::Fit(Size::new(40, 40)), size);
    setup.canvas.set_picture(Some(wanted));
    setup.canvas.view = at([120.0, 60.0], 0.1);
    let (waiting, next) = setup.draw(false);
    assert_eq!((waiting == before, next), (true, Next::Idle));
    assert_eq!(setup.canvas.shown().unwrap().key.source.0[0], 1);

    let image = plain(200);
    let srgb = ColorSource::Srgb;
    let small = Size::new(40, 40);
    setup.upload(wanted.key, small, srgb, Layout::Rgba8, false, image.bytes());
    let (fitted, next) = setup.draw(false);
    assert_eq!(next, Next::Idle);
    assert_eq!(fitted.pixel(30, 60)[0], CANVAS[0]);
    assert_eq!(fitted.pixel(101, 41)[0], 200);

    // Full resolution takes the same place. Until it is there the reduced one follows the view.
    wanted.key.stage = SurfaceStage::Full;
    setup.canvas.set_picture(Some(wanted));
    setup.canvas.view = at([100.0, 60.0], 0.1);
    let (moved, next) = setup.draw(false);
    assert_eq!(next, Next::Now);
    assert_eq!(moved.pixel(81, 41)[0], 200);
    assert!(setup.canvas.frame().is_some());

    setup.canvas.set_picture(None);
    let (empty, _) = setup.draw(false);
    assert_eq!(empty.pixel(100, 60)[0], CANVAS[0]);
    assert!(setup.canvas.frame().is_none());
}

#[test]
fn a_picture_settles_on_whole_pixels_when_it_stops() {
    let Some(mut setup) = setup() else { return };
    setup.show(1, &pattern(30, 20, false), false);
    setup.canvas.view = at([80.0, 60.0], 2.0);
    assert_eq!(setup.draw(false).1, Next::Idle);
    let moved = at([80.3, 60.4], 2.0);
    setup.canvas.view = moved;
    assert_eq!(setup.draw(false).1, Next::Now);
    assert_eq!(setup.canvas.shown_view(), Some(moved));
    assert_eq!(setup.draw(false).1, Next::Idle);
    assert_eq!(setup.canvas.shown_view(), Some(at([80.0, 60.0], 2.0)));
    // The value of the owner is never changed, or the snap would add up over time.
    assert_eq!(setup.canvas.view, moved);
}
