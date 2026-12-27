//! `first.wgsl` on WARP, lavapipe and Metal.

use fm_gpu::wgpu::TextureFormat;
use fm_gpu::{
    DisplayTransform, FirstFrame, FirstPipeline, GpuContext, GpuOptions, PictureAlpha, PictureData,
    PictureDraw, PictureError, PictureTexture, PipelineError, Rect, SDR_FORMAT, Sampling,
    ShaderLibrary, Strip,
};
use fm_gpu_test::{Image, Limit, TEST_ADAPTER, assert_reference, compare, headless, render};

const CANVAS: [u8; 3] = [20, 22, 26];
const OPAQUE_CANVAS: [u8; 4] = [20, 22, 26, 255];
const STRIP: Strip = Strip {
    height: 12.0,
    color: [32, 35, 41],
};

/// 8 x 6 pixels, each with its own colour. The script that made the references has the same rule.
fn pattern() -> Image {
    Image::from_fn(8, 6, |x, y| {
        let checker = if (x + y) % 2 == 0 { 255 } else { 0 };
        [(x * 36) as u8, (y * 51) as u8, checker, 255]
    })
}

fn upload(gpu: &GpuContext, image: &Image) -> PictureTexture {
    let data = PictureData::srgb8(image.width, image.height, image.bytes());
    PictureTexture::upload(gpu, &data).expect("the pattern uploads")
}

fn draw(gpu: &GpuContext, size: [u32; 2], format: TextureFormat, frame: &FirstFrame) -> Image {
    let pipeline =
        FirstPipeline::new(gpu, &ShaderLibrary::new(), format).expect("first.wgsl is valid");
    render(gpu, size, format, |view| {
        pipeline.render(gpu, view, size, &DisplayTransform::SRGB, frame);
    })
}

/// The adapter report of task A1.
#[test]
fn the_test_adapter_opens_and_reports() {
    let Some(gpu) = headless() else { return };
    eprintln!("{:#?}", gpu.caps);
    assert_eq!(gpu.caps.software, !cfg!(target_os = "macos"));
    assert!(!gpu.is_lost());
    assert!(gpu.caps.max_texture_2d >= 8192);
    assert_eq!(gpu.caps.adapter_luid.is_some(), cfg!(windows));
}

#[test]
fn an_unknown_adapter_name_falls_back() {
    if headless().is_none() {
        return;
    }
    let options = GpuOptions {
        software: TEST_ADAPTER,
        adapter_name: Some("no such adapter".into()),
        ..Default::default()
    };
    let gpu = GpuContext::open(&options).unwrap();
    assert_eq!(gpu.reopen(&options).unwrap().generation, gpu.generation + 1);
}

#[test]
fn an_enlarged_picture_matches_the_reference() {
    let Some(gpu) = headless() else { return };
    let picture = upload(&gpu, &pattern());
    let frame = FirstFrame {
        canvas: CANVAS,
        strip: Some(STRIP),
        picture: Some(PictureDraw::new(
            &picture,
            Rect::new(40.0, 26.0, 80.0, 60.0),
        )),
    };
    let image = draw(&gpu, [160, 100], SDR_FORMAT, &frame);
    assert_reference(
        &gpu,
        env!("CARGO_MANIFEST_DIR"),
        "first-nearest",
        &image,
        Limit::Steps(1),
    );
}

#[test]
fn a_filtered_picture_matches_the_reference() {
    let Some(gpu) = headless() else { return };
    let picture = upload(&gpu, &pattern());
    let frame = FirstFrame {
        canvas: CANVAS,
        strip: Some(STRIP),
        picture: Some(PictureDraw {
            sampling: Sampling::Linear,
            ..PictureDraw::new(&picture, Rect::new(16.0, 14.0, 128.0, 84.0))
        }),
    };
    let image = draw(&gpu, [160, 100], SDR_FORMAT, &frame);
    assert_reference(
        &gpu,
        env!("CARGO_MANIFEST_DIR"),
        "first-linear",
        &image,
        Limit::SHADED,
    );
}

#[test]
fn at_100_percent_every_pixel_arrives() {
    let Some(gpu) = headless() else { return };
    let source = Image::from_fn(256, 200, |x, y| {
        [x as u8, y as u8, (x * 7 + y * 13) as u8, 255]
    });
    let picture = upload(&gpu, &source);
    let frame = FirstFrame {
        picture: Some(PictureDraw::new(
            &picture,
            Rect::new(0.0, 0.0, 256.0, 200.0),
        )),
        ..Default::default()
    };
    for format in [SDR_FORMAT, TextureFormat::Rgba8Unorm] {
        let image = draw(&gpu, [256, 200], format, &frame);
        compare(&image, &source, Limit::Steps(1)).unwrap();
    }
}

#[test]
fn every_exif_orientation_turns_the_picture_upright() {
    let Some(gpu) = headless() else { return };
    let upright = pattern();
    let (w, h) = (upright.width, upright.height);
    for orientation in 1..=8 {
        // Where the file stores the pixel that belongs at (x, y).
        let turned = orientation >= 5;
        let stored = Image::from_fn(if turned { h } else { w }, if turned { w } else { h }, {
            |u, v| {
                let (x, y) = match orientation {
                    1 => (u, v),
                    2 => (w - 1 - u, v),
                    3 => (w - 1 - u, h - 1 - v),
                    4 => (u, h - 1 - v),
                    5 => (v, u),
                    6 => (w - 1 - v, u),
                    7 => (w - 1 - v, h - 1 - u),
                    _ => (v, h - 1 - u),
                };
                upright.pixel(x, y)
            }
        });
        let picture = upload(&gpu, &stored);
        let frame = FirstFrame {
            picture: Some(PictureDraw {
                orientation,
                ..PictureDraw::new(&picture, Rect::new(0.0, 0.0, w as f32, h as f32))
            }),
            ..Default::default()
        };
        let image = draw(&gpu, [w, h], SDR_FORMAT, &frame);
        compare(&image, &upright, Limit::Steps(1))
            .unwrap_or_else(|error| panic!("orientation {orientation}: {error}"));
    }
}

#[test]
fn transparent_pixels_show_the_canvas() {
    let Some(gpu) = headless() else { return };
    let source = Image::from_fn(2, 1, |x, _| [200, 100, 50, if x == 0 { 0 } else { 255 }]);
    let draw_as = |alpha| {
        let data = PictureData {
            alpha,
            ..PictureData::srgb8(2, 1, source.bytes())
        };
        let picture = PictureTexture::upload(&gpu, &data).unwrap();
        let frame = FirstFrame {
            canvas: CANVAS,
            strip: None,
            picture: Some(PictureDraw::new(&picture, Rect::new(0.0, 0.0, 2.0, 1.0))),
        };
        draw(&gpu, [2, 1], SDR_FORMAT, &frame)
    };
    let expected = |first| {
        Image::from_fn(
            2,
            1,
            |x, _| if x == 0 { first } else { [200, 100, 50, 255] },
        )
    };
    compare(
        &draw_as(PictureAlpha::Straight),
        &expected(OPAQUE_CANVAS),
        Limit::Steps(1),
    )
    .unwrap();
    compare(
        &draw_as(PictureAlpha::Opaque),
        &expected([200, 100, 50, 255]),
        Limit::Steps(1),
    )
    .unwrap();
}

/// Transparent texels are red here and must not tint the edge of the green ones.
#[test]
fn an_enlarged_edge_takes_no_colour_from_transparent_texels() {
    let Some(gpu) = headless() else { return };
    let source = Image::from_fn(2, 1, |x, _| {
        if x == 0 {
            [255, 0, 0, 0]
        } else {
            [0, 255, 0, 255]
        }
    });
    let data = PictureData {
        alpha: PictureAlpha::Straight,
        ..PictureData::srgb8(2, 1, source.bytes())
    };
    let picture = PictureTexture::upload(&gpu, &data).unwrap();
    let frame = FirstFrame {
        picture: Some(PictureDraw {
            sampling: Sampling::Linear,
            ..PictureDraw::new(&picture, Rect::new(0.0, 0.0, 16.0, 8.0))
        }),
        ..Default::default()
    };
    let image = draw(&gpu, [16, 8], SDR_FORMAT, &frame);
    assert!(image.pixels.iter().all(|&[r, _, b, _]| r <= 1 && b <= 1));
    // The black canvas shines through half of the green in the middle.
    let green = [0, 7, 8, 15].map(|x| image.pixel(x, 4)[1]);
    assert_eq!((green[0], green[3]), (0, 255));
    assert!(
        green[1] > 90 && green[1] < green[2] && green[2] < 165,
        "{green:?}"
    );
}

#[test]
fn a_pipeline_the_device_rejects_is_an_error() {
    let Some(gpu) = headless() else { return };
    // The shader writes floats, which an integer target cannot take.
    let result = FirstPipeline::new(&gpu, &ShaderLibrary::new(), TextureFormat::Rgba8Uint);
    assert!(matches!(result, Err(PipelineError::Gpu(_))));
}

#[test]
fn a_picture_above_the_texture_limit_is_an_error() {
    let Some(gpu) = headless() else { return };
    let width = gpu.caps.max_texture_2d + 1;
    let row = vec![0; width as usize * 4];
    let result = PictureTexture::upload(&gpu, &PictureData::srgb8(width, 1, &row));
    assert!(matches!(result, Err(PictureError::TooLarge { .. })));
}
