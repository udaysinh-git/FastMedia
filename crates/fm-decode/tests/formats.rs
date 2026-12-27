//! One small file per format: it has the expected size, and its corners have the expected colours.

use std::sync::Arc;

use fm_core::{ByteSource, Cancel, DecodeCtx, DecodeReq, Decoded, FormatId, Limits, Quality, Size};
use fm_decode::{Opened, Prepared, Thumb, decode_thumb};
use fm_testkit::corpus;

fn with_ctx<T>(f: impl FnOnce(&DecodeCtx) -> T) -> T {
    let (cancel, limits) = (Cancel::new(), Limits::for_open());
    f(&DecodeCtx::new(&cancel, &limits))
}

/// Without the name, so the content alone has to tell the format.
fn open(name: &str) -> Opened {
    let source: Arc<dyn ByteSource> = corpus(name);
    let opened = with_ctx(|ctx| fm_decode::open(&source, None, ctx));
    opened.unwrap_or_else(|e| panic!("{name}: {e}"))
}

fn thumb(name: &str) -> Thumb {
    let mut opened = open(name);
    let thumb = with_ctx(|ctx| decode_thumb(&mut *opened.reader, 64, ctx));
    thumb.unwrap_or_else(|e| panic!("{name}: {e}"))
}

/// The scene of `corpus/make.py` in sRGB, after every step from the file to the grid. It is red at
/// the top left, blue at the bottom right and yellow in the middle.
fn assert_scene(name: &str) {
    let thumb = thumb(name);
    let pixels = &thumb.pixels;
    let at = |u: f32, v: f32| {
        let x = (u * pixels.width as f32) as usize;
        let row = pixels.row((v * pixels.height as f32) as u32);
        [row[x * 4], row[x * 4 + 1], row[x * 4 + 2]]
    };
    let [r, g, b] = at(0.06, 0.06);
    assert!(r > 200 && g < 70 && b < 70, "{name}: top left {r} {g} {b}");
    let [r, g, b] = at(0.94, 0.94);
    assert!(
        r < 70 && g < 70 && b > 200,
        "{name}: bottom right {r} {g} {b}"
    );
    let [r, g, b] = at(0.42, 0.42);
    assert!(r > 200 && g > 190 && b < 110, "{name}: middle {r} {g} {b}");
}

/// The size, all three ways to the pixels, and the colours.
fn assert_decodes(name: &str, size: Size) {
    let mut opened = open(name);
    assert_eq!(opened.reader.info().full_size(), size, "{name}");
    for request in [DecodeReq::FULL, DecodeReq::fit(Size::new(40, 40))] {
        let found: Decoded = with_ctx(|ctx| opened.reader.decode(&request, ctx))
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(found.full_size, size, "{name}");
        // Drawings have no size of their own in pixels.
        if found.quality == Quality::Full && opened.reader.info().format != FormatId::Svg {
            assert_eq!(found.base.size(), opened.reader.info().size, "{name}");
        }
        let prepared = Prepared::new(&found.base).expect("the picture can be prepared");
        assert!(!prepared.profile_ignored, "{name}");
    }
    assert_scene(name);
}

/// The smaller version in the file, which the viewer shows first.
fn assert_preview(name: &str, size: Size) {
    let mut opened = open(name);
    let preview = with_ctx(|ctx| opened.reader.preview(64, ctx));
    let preview = preview.unwrap_or_else(|e| panic!("{name}: {e}"));
    let preview = preview.unwrap_or_else(|| panic!("{name}: none"));
    assert_eq!(preview.base.size(), size, "{name}");
    assert_eq!(preview.quality, Quality::Preview, "{name}");
}

/// Files that end early or have wrong bytes give an error or a picture, and never a crash.
fn assert_survives(name: &str) {
    let good = fm_testkit::corpus_bytes(name);
    let cut = |parts: usize| good[..good.len() * parts / 8].to_vec();
    let mut files: Vec<Vec<u8>> = (1..8).map(cut).collect();
    for step in [7, 31, 101] {
        let mut wrong = good.clone();
        for byte in wrong.iter_mut().skip(40).step_by(step) {
            *byte ^= 0x55;
        }
        files.push(wrong);
    }
    for file in files {
        let source: Arc<dyn ByteSource> = Arc::new(fm_core::MemorySource::new(file));
        let result = with_ctx(|ctx| {
            let mut opened = fm_decode::open(&source, None, ctx)?;
            opened.reader.decode(&DecodeReq::FULL, ctx)
        });
        let is_crash = matches!(result, Err(fm_core::DecodeError::Crashed));
        assert!(!is_crash, "{name}: a panic");
    }
}

#[test]
fn heic() {
    assert_decodes("photo.heic", Size::new(160, 120));
    assert_preview("photo.heic", Size::new(64, 48));
    assert_survives("photo.heic");
}

#[test]
fn avif() {
    assert_decodes("photo.avif", Size::new(160, 120));
    assert_survives("photo.avif");
}

#[test]
fn jxl() {
    assert_decodes("photo.jxl", Size::new(160, 120));
    assert_decodes("lossless.jxl", Size::new(61, 47));
    assert_survives("photo.jxl");
}

#[test]
fn tiff() {
    for name in ["strips.tif", "tiles.tif"] {
        assert_decodes(name, Size::new(61, 47));
        assert_survives(name);
    }
}

#[test]
fn raw_previews() {
    for kind in ["cr2", "cr3", "nef", "arw", "dng", "raf", "orf", "rw2"] {
        let name = format!("photo.{kind}");
        assert_decodes(&name, Size::new(160, 120));
        assert_survives(&name);
    }
}

#[test]
fn svg() {
    assert_decodes("drawing.svg", Size::new(100, 80));
    assert_survives("drawing.svg");
}

#[test]
fn psd() {
    for name in ["rgb.psd", "cmyk16.psd"] {
        assert_decodes(name, Size::new(61, 47));
        assert_survives(name);
    }
}

#[test]
fn exr() {
    for name in ["small.exr", "rgba.exr"] {
        assert_decodes(name, Size::new(61, 47));
        assert_survives(name);
    }
}

#[test]
fn textures() {
    assert_decodes("bc1.dds", Size::new(64, 48));
    for name in ["bc3.dds", "plain.dds", "zstd.ktx2"] {
        assert_decodes(name, Size::new(61, 47));
        assert_survives(name);
    }
}
