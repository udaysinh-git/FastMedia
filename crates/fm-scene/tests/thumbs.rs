//! Thumbnails from the upload to the browser layer.

// The setting in clippy.toml covers only the test functions themselves.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use fm_core::{
    Cancel, Size, SourceKey, SurfaceKey, SurfaceStage, TextureAlpha, TextureClass, TextureDesc,
    ThumbBucket, UploadFormat, Uploader,
};
use fm_gpu::{GpuContext, PoolHooks, Rect, SRGB_TO_REC2020, ShaderLibrary, TexturePool};
use fm_gpu_test::{headless, read_back, render};
use fm_scene::{Compositor, SurfaceStore, ThumbFit, ThumbPainter, ThumbQuad};

const BACK: [u8; 3] = [20, 22, 26];
const PLATE: [u8; 4] = [60, 60, 60, 255];

fn key(id: u8) -> SurfaceKey {
    SurfaceKey {
        source: SourceKey([id; 16]),
        page: 0,
        stage: SurfaceStage::Thumb(ThumbBucket::Px128),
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
