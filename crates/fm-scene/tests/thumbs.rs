//! Thumbnails from the upload to the browser layer.

// The setting in clippy.toml covers only the test functions themselves.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;
use std::time::Instant;

use fm_core::{
    Cancel, Size, SourceKey, SurfaceKey, SurfaceStage, TextureAlpha, TextureClass, TextureDesc,
    ThumbBucket, UploadFormat, Uploader,
};
use fm_gpu::{GpuContext, PoolHooks, Rect, SRGB_TO_REC2020, ShaderLibrary, TexturePool, wgpu};
use fm_gpu_test::{headless, read_back, render};
use fm_scene::{Compositor, SurfaceStore, ThumbFit, ThumbPainter, ThumbQuad};

const BACK: [u8; 3] = [20, 22, 26];
const PLATE: [u8; 4] = [60, 60, 60, 255];

fn key(id: u8) -> SurfaceKey {
    SurfaceKey {
        source: SourceKey([id; 16]),
        page: 0,
        stage: SurfaceStage::Thumb(ThumbBucket::Px160),
    }
}

fn upload(pool: &TexturePool, id: u8, size: Size, color: [u8; 4]) {
    let desc = TextureDesc {
        key: key(id),
        size,
        format: UploadFormat::Rgba8Srgb,
        alpha: TextureAlpha::Opaque,
        to_working: SRGB_TO_REC2020,
        mips: false,
        class: TextureClass::Thumb,
    };
    let mut lease = pool.begin(&desc).unwrap();
    let rows = color.repeat(size.pixels() as usize);
    lease.write(0, &rows, &Cancel::new()).unwrap();
    lease.finish().unwrap();
}

/// One colour of odd values in mode 6 of BC7: both ends are the same.
fn bc7(color: [u8; 3], size: Size) -> Vec<u8> {
    let [r, g, b] = color;
    let mut bits = (1_u128 << 6) | (3 << 63);
    for (n, value) in [r, r, g, g, b, b, 255, 255].into_iter().enumerate() {
        assert_eq!(value % 2, 1);
        bits |= u128::from(value / 2) << (7 + 7 * n);
    }
    let blocks = size.width.div_ceil(4) * size.height.div_ceil(4);
    bits.to_le_bytes().repeat(blocks as usize)
}

/// The left half red, the right half blue, in BC1.
fn tiny() -> Vec<u8> {
    let block = |color: u16| [color.to_le_bytes(), color.to_le_bytes(), [0; 2], [0; 2]].concat();
    let row = [block(0xf800).repeat(4), block(0x001f).repeat(4)].concat();
    row.repeat(8)
}

fn upload_blocks(pool: &TexturePool, id: u8, size: Size, format: UploadFormat, blocks: &[u8]) {
    let stage = match format {
        UploadFormat::Bc1Srgb => SurfaceStage::Tiny,
        _ => key(id).stage,
    };
    let desc = TextureDesc {
        key: SurfaceKey { stage, ..key(id) },
        size,
        format,
        alpha: TextureAlpha::Opaque,
        to_working: SRGB_TO_REC2020,
        mips: false,
        class: TextureClass::Thumb,
    };
    let mut lease = pool.begin(&desc).unwrap();
    lease.write(0, blocks, &Cancel::new()).unwrap();
    lease.finish().unwrap();
}

/// Blocks as they come from the disk, on the adapter as it is and as one that cannot read them.
#[test]
fn compressed_thumbnails_look_the_same_on_every_adapter() {
    let Some(mut gpu) = headless() else { return };
    eprintln!("the adapter reads blocks: {}", gpu.caps.bc);
    let mut library = ShaderLibrary::new();
    fm_scene::add_shaders(&mut library);
    let (red, blue) = ([201, 31, 21], [11, 41, 221]);
    let supported = gpu.caps.bc;
    for bc in [false, true] {
        if bc && !supported {
            continue;
        }
        gpu.caps.bc = bc;
        let mut painter = ThumbPainter::new(&gpu, &library).unwrap();
        painter.warm_up(&gpu);
        let hooks = PoolHooks {
            wake: Arc::new(|| {}),
            evicted: Arc::new(|_| {}),
        };
        let pool = TexturePool::new(&gpu, hooks);
        // Neither side of the second one is a multiple of 4.
        let sizes = [Size::new(160, 80), Size::new(53, 107)];
        for (id, color, size) in [(1, red, sizes[0]), (2, blue, sizes[1])] {
            let blocks = bc7(color, size);
            upload_blocks(&pool, id, size, UploadFormat::Bc7Srgb, &blocks);
        }
        let side = Size::new(32, 32);
        // Neighbours, which go to the GPU in one copy.
        let green = [0xe0, 0x07, 0xe0, 0x07, 0, 0, 0, 0].repeat(64);
        let desc = |id| TextureDesc {
            key: SurfaceKey {
                stage: SurfaceStage::Tiny,
                ..key(id)
            },
            size: side,
            format: UploadFormat::Bc1Srgb,
            alpha: TextureAlpha::Opaque,
            to_working: SRGB_TO_REC2020,
            mips: false,
            class: TextureClass::Thumb,
        };
        let half = tiny();
        let all = [(desc(4), &green[..]), (desc(3), &half), (desc(5), &green)];
        pool.upload_all(&all).unwrap();
        pool.upload_all(&all).unwrap();
        let short = pool.upload_all(&[(desc(6), &green[1..])]);
        assert_eq!(short, Err(fm_core::UploadError::Incomplete));
        copy(&gpu, &pool);
        let quad = |id, stage, x, width| ThumbQuad {
            key: Some(SurfaceKey { stage, ..key(id) }),
            cell: Rect::new(x, 10.0, width, 80.0),
            fit: ThumbFit::Contain,
            radius: 0.0,
            opacity: 1.0,
            placeholder: PLATE,
        };
        let quads = [
            quad(1, key(1).stage, 10.0, 80.0),
            quad(2, key(2).stage, 110.0, 80.0),
            // A wide picture in its own shape.
            quad(3, SurfaceStage::Tiny, 200.0, 90.0),
            quad(5, SurfaceStage::Tiny, 300.0, 90.0),
        ];
        let mut missing = 0;
        let image = render(&gpu, [400, 100], Compositor::LAYER_FORMAT, |target| {
            let mut encoder = gpu.device.create_command_encoder(&Default::default());
            let clip = Rect::new(0.0, 0.0, 400.0, 100.0);
            missing = painter.draw(&gpu, &mut encoder, target, &pool, Some(BACK), clip, &quads);
            gpu.queue.submit([encoder.finish()]);
        });
        assert_eq!(missing, 0);
        let near = |x, y, wanted: [u8; 3]| {
            let found = image.pixel(x, y);
            let far = found.iter().zip(wanted).any(|(a, b)| a.abs_diff(b) > 2);
            assert!(
                !far,
                "{found:?} is not {wanted:?} at {x}, {y}, blocks: {bc}"
            );
        };
        near(50, 50, red);
        near(11, 31, red);
        near(50, 25, BACK);
        near(150, 11, blue);
        near(150, 88, blue);
        near(110, 50, BACK);
        for y in [11, 88] {
            near(201, y, [255, 0, 0]);
            near(288, y, [0, 0, 255]);
            near(345, y, [0, 255, 0]);
        }

        let frame = pool.frame(&key(2)).unwrap();
        let copied = read_back(&gpu, frame.view.texture());
        assert_eq!((copied.width, copied.height), (53, 107));
        for at in [copied.pixel(0, 0), copied.pixel(52, 106)] {
            let far = at.iter().zip(blue).any(|(a, b)| a.abs_diff(b) > 1);
            assert!(!far, "{at:?} is not {blue:?}, blocks: {bc}");
        }
    }
}

/// How long the first picture of each kind takes, step by step, since it is what a folder waits for.
#[test]
fn the_first_pictures_are_timed() {
    let Some(gpu) = headless().filter(|gpu| gpu.caps.bc) else {
        return;
    };
    let mut library = ShaderLibrary::new();
    fm_scene::add_shaders(&mut library);
    let mut painter = ThumbPainter::new(&gpu, &library).unwrap();
    let hooks = PoolHooks {
        wake: Arc::new(|| {}),
        evicted: Arc::new(|_| {}),
    };
    let pool = TexturePool::new(&gpu, hooks);
    let time = |name: &str, step: &mut dyn FnMut()| {
        let start = Instant::now();
        step();
        let done = start.elapsed();
        gpu.device
            .poll(wgpu::PollType::wait_indefinitely())
            .unwrap();
        let [done, ready] = [done, start.elapsed()].map(|time| time.as_secs_f64() * 1e3);
        eprintln!("MEASURED {name}: {done:.1} ms, on the GPU after {ready:.1} ms");
    };
    let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: 1280,
            height: 800,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: Compositor::LAYER_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let target = texture.create_view(&Default::default());
    let mut draw = |key| {
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        let area = Rect::new(0.0, 0.0, 1280.0, 800.0);
        let quad = ThumbQuad {
            key,
            cell: Rect::new(10.0, 10.0, 160.0, 160.0),
            fit: ThumbFit::Contain,
            radius: 4.0,
            opacity: 1.0,
            placeholder: PLATE,
        };
        painter.draw(
            &gpu,
            &mut encoder,
            &target,
            &pool,
            Some(BACK),
            area,
            &[quad],
        );
        gpu.queue.submit([encoder.finish()]);
    };
    time("a plate", &mut || draw(None));
    let warm = ThumbPainter::new(&gpu, &library).unwrap();
    time("warm up", &mut || warm.warm_up(&gpu));
    let side = Size::new(32, 32);
    let (large, small) = (bc7([201, 31, 21], Size::new(160, 160)), tiny());
    for id in [1, 2] {
        upload_blocks(
            &pool,
            id,
            Size::new(160, 160),
            UploadFormat::Bc7Srgb,
            &large,
        );
        time(&format!("copy {id} of 160"), &mut || copy(&gpu, &pool));
        let first = Some(key(id));
        time(&format!("draw {id} of 160"), &mut || draw(first));
        time(&format!("draw {id} again"), &mut || draw(first));
        upload_blocks(&pool, id, side, UploadFormat::Bc1Srgb, &small);
        time(&format!("copy {id} tiny"), &mut || copy(&gpu, &pool));
        let tiny = Some(SurfaceKey {
            stage: SurfaceStage::Tiny,
            ..key(id)
        });
        time(&format!("draw {id} tiny"), &mut || draw(tiny));
    }
}

fn copy(gpu: &GpuContext, pool: &TexturePool) {
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    assert!(!pool.record(gpu, &mut encoder, 32 << 20));
    gpu.queue.submit([encoder.finish()]);
    pool.submitted(gpu);
}

#[test]
fn a_grid_shows_pictures_and_plates() {
    let Some(gpu) = headless() else { return };
    let mut library = ShaderLibrary::new();
    fm_scene::add_shaders(&mut library);
    let mut painter = ThumbPainter::new(&gpu, &library).unwrap();
    let hooks = PoolHooks {
        wake: Arc::new(|| {}),
        evicted: Arc::new(|_| {}),
    };
    let pool = TexturePool::new(&gpu, hooks);
    let (red, blue) = ([200, 30, 20, 255], [10, 40, 220, 255]);
    upload(&pool, 1, Size::new(128, 64), red);
    upload(&pool, 2, Size::new(64, 128), blue);

    let quad = |id, x, fit| ThumbQuad {
        key: Some(key(id)),
        cell: Rect::new(x, 10.0, 80.0, 80.0),
        fit,
        radius: 0.0,
        opacity: 1.0,
        placeholder: PLATE,
    };
    let quads = [
        quad(1, 10.0, ThumbFit::Contain),
        quad(2, 110.0, ThumbFit::Cover),
        quad(3, 210.0, ThumbFit::Contain),
    ];
    let mut draw = |quads: &[ThumbQuad]| {
        let mut missing = 0;
        let image = render(&gpu, [300, 100], Compositor::LAYER_FORMAT, |target| {
            let mut encoder = gpu.device.create_command_encoder(&Default::default());
            let clip = Rect::new(0.0, 0.0, 250.0, 100.0);
            missing = painter.draw(&gpu, &mut encoder, target, &pool, Some(BACK), clip, quads);
            gpu.queue.submit([encoder.finish()]);
        });
        (missing, image)
    };
    let back = [BACK[0], BACK[1], BACK[2], 255];

    let (missing, plates) = draw(&quads);
    assert_eq!(missing, 3, "nothing has been copied yet");
    assert_eq!(plates.pixel(50, 50), PLATE);

    let revision = pool.thumb_revision();
    copy(&gpu, &pool);
    assert_ne!(pool.thumb_revision(), revision);
    assert_eq!(pool.thumb_size(&key(1)), Some([128, 64]));
    let (missing, image) = draw(&quads);
    assert_eq!(missing, 1);
    let near = |found: [u8; 4], wanted: [u8; 4]| {
        let far = found.iter().zip(wanted).any(|(a, b)| a.abs_diff(b) > 1);
        assert!(!far, "{found:?} is not {wanted:?}");
    };
    // The wide picture leaves bars above and below, and its edge is not mixed with other texels.
    near(image.pixel(50, 25), back);
    near(image.pixel(50, 30), red);
    near(image.pixel(89, 69), red);
    near(image.pixel(50, 74), back);
    near(image.pixel(110, 10), blue);
    near(image.pixel(189, 89), blue);
    near(image.pixel(230, 50), PLATE);
    near(image.pixel(260, 50), back);

    // The same thumbnail as the source of a flight.
    let frame = pool.frame(&key(1)).unwrap();
    assert_eq!(frame.size, [128, 64]);
    let copied = read_back(&gpu, frame.view.texture());
    assert_eq!((copied.width, copied.height), (128, 64));
    assert_eq!(copied.pixel(127, 63), red);
}
