//! Compares decoded corpus files with the pictures that `golden/make.py` wrote.

use std::path::Path;
use std::sync::Arc;

use fm_core::{
    ByteSource, Cancel, DecodeCtx, DecodeError, DecodeReq, Decoded, FormatId, Limits, MemorySource,
    Orientation, PixelBuf, Quality, Size,
};
use fm_decode::Opened;
use fm_testkit::{ScriptedSource, compare, corpus, corpus_bytes, fnv1a};

/// The pixels of `corpus/c.png` as RGBA.
const C_PNG: u64 = 0xcb45_1190_31d2_42de;

fn with_ctx<T>(f: impl FnOnce(&DecodeCtx) -> T) -> T {
    let (cancel, limits) = (Cancel::new(), Limits::for_open());
    f(&DecodeCtx::new(&cancel, &limits))
}

fn open(source: Arc<dyn ByteSource>) -> Result<Opened, DecodeError> {
    with_ctx(|ctx| fm_decode::open(&source, None, ctx))
}

fn decode(source: Arc<dyn ByteSource>, req: DecodeReq) -> Result<Decoded, DecodeError> {
    let mut opened = open(source)?;
    with_ctx(|ctx| opened.reader.decode(&req, ctx))
}

fn golden(name: &str) -> Arc<PixelBuf> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(name);
    let source = MemorySource::new(std::fs::read(path).expect("reference picture"));
    let decoded = decode(Arc::new(source), DecodeReq::FULL).expect("reference picture");
    decoded.base
}

/// Colour of the displayed picture at a point from 0 to 1.
fn displayed(picture: &Decoded, at: [f32; 2]) -> [u8; 3] {
    let [u, v] = picture.orientation.to_stored(at);
    let base = &picture.base;
    let x = (u * base.width as f32) as usize;
    let row = base.row((v * base.height as f32) as u32);
    [row[x * 4], row[x * 4 + 1], row[x * 4 + 2]]
}

/// Both photos show a red field at the top left and a blue one at the bottom right.
fn assert_upright(picture: &Decoded) {
    let [r, g, b] = displayed(picture, [0.03, 0.03]);
    assert!(r > 200 && g < 60 && b < 60, "top left is {r} {g} {b}");
    let [r, g, b] = displayed(picture, [0.97, 0.97]);
    assert!(r < 60 && g < 60 && b > 200, "bottom right is {r} {g} {b}");
}

#[test]
fn full_jpegs_match_libjpeg_turbo() {
    for (name, reference) in [("a.jpg", "a.png"), ("b.jpg", "b.png")] {
        let found = decode(corpus(name), DecodeReq::FULL).unwrap();
        assert_eq!(found.base.size(), Size::new(640, 480));
        assert_eq!(found.quality, Quality::Full);
        assert_upright(&found);
        let difference = compare(found.base.bytes(), golden(reference).bytes());
        assert!(difference.max <= 2, "{name}: {difference:?}");
        assert!(difference.mean <= 0.5, "{name}: {difference:?}");
    }
}

#[test]
fn reduced_jpegs_match_libjpeg_turbo() {
    // The area is given as displayed, and b.jpg is stored on its side.
    for (name, reference, area) in [
        ("a.jpg", "a-2of8.png", Size::new(160, 120)),
        ("b.jpg", "b-2of8.png", Size::new(120, 160)),
    ] {
        let found = decode(corpus(name), DecodeReq::fit(area)).unwrap();
        assert_eq!(found.base.size(), Size::new(160, 120));
        assert_eq!(found.quality, Quality::Fit);
        assert_upright(&found);
        let difference = compare(found.base.bytes(), golden(reference).bytes());
        assert!(difference.mean <= 2.0, "{name}: {difference:?}");
    }
}

#[test]
fn sizes_are_those_of_the_displayed_picture() {
    let upright = open(corpus("a.jpg")).unwrap();
    assert_eq!(upright.sniffed.format, FormatId::Jpeg);
    assert_eq!(upright.reader.info().orientation, Orientation::Normal);
    assert_eq!(upright.reader.info().full_size(), Size::new(640, 480));

    let turned = open(corpus("b.jpg")).unwrap();
    assert_eq!(turned.reader.info().size, Size::new(640, 480));
    assert_eq!(turned.reader.info().orientation, Orientation::Rotate90);
    assert_eq!(turned.reader.info().full_size(), Size::new(480, 640));

    let small = decode(corpus("b.jpg"), DecodeReq::fit(Size::new(100, 100))).unwrap();
    assert_eq!(small.full_size, Size::new(480, 640));
}

#[test]
fn the_exif_thumbnail_is_the_preview() {
    let mut opened = open(corpus("b.jpg")).unwrap();
    let preview = with_ctx(|ctx| opened.reader.preview(640, ctx));
    let preview = preview.unwrap().unwrap();
    assert_eq!(preview.quality, Quality::Preview);
    assert_eq!(preview.base.size(), Size::new(160, 120));
    assert_eq!(preview.full_size, Size::new(480, 640));
    assert_upright(&preview);
    let difference = compare(preview.base.bytes(), golden("b-2of8.png").bytes());
    assert!(difference.mean < 8.0, "{difference:?}");

    let mut plain = open(corpus("a.jpg")).unwrap();
    let none = with_ctx(|ctx| plain.reader.preview(160, ctx));
    assert!(none.unwrap().is_none());
}

#[test]
fn png_pixels_are_exact() {
    let found = decode(corpus("c.png"), DecodeReq::FULL).unwrap();
    assert_eq!(found.base.size(), Size::new(320, 200));
    assert_eq!(fnv1a(found.base.bytes()), C_PNG);
    let interlaced = golden("c-interlaced.png");
    assert_eq!(fnv1a(interlaced.bytes()), C_PNG);
}

#[test]
fn a_file_read_in_pieces_gives_the_same_picture() {
    for name in ["a.jpg", "c.png"] {
        let whole = decode(corpus(name), DecodeReq::FULL).unwrap();
        let source = ScriptedSource::new(corpus_bytes(name)).short_reads(777);
        let pieces = decode(Arc::new(source), DecodeReq::FULL).unwrap();
        assert_eq!(fnv1a(whole.base.bytes()), fnv1a(pieces.base.bytes()));
    }
}

#[test]
fn a_file_that_ends_early_shows_what_is_there() {
    for (name, whole) in [("a.jpg", "a.png"), ("c.png", "../../../../corpus/c.png")] {
        let bytes = corpus_bytes(name);
        let cut = bytes[..bytes.len() * 3 / 4].to_vec();
        let result = decode(Arc::new(MemorySource::new(cut)), DecodeReq::FULL);
        let Err(DecodeError::Damaged {
            partial: Some(partial),
            ..
        }) = result
        else {
            panic!("{name} gave {result:?}");
        };
        let whole = golden(whole);
        assert_eq!(partial.base.size(), whole.size());
        let top = whole.bytes().len() / 4;
        let difference = compare(&partial.base.bytes()[..top], &whole.bytes()[..top]);
        assert!(difference.max <= 2, "{name}: {difference:?}");
    }
}

#[test]
fn damaged_files_never_crash() {
    for name in ["a.jpg", "b.jpg", "c.png"] {
        let bytes = corpus_bytes(name);
        let step = bytes.len() / 40;
        for at in (0..bytes.len()).step_by(step) {
            let cut = bytes[..at].to_vec();
            let mut changed = bytes.clone();
            changed[at] ^= 0x55;
            for file in [cut, changed] {
                for req in [DecodeReq::FULL, DecodeReq::fit(Size::new(100, 100))] {
                    let result = decode(Arc::new(MemorySource::new(file.clone())), req);
                    let crashed = matches!(result, Err(DecodeError::Crashed));
                    assert!(!crashed, "{name} damaged at {at}");
                }
            }
        }
    }
}

#[test]
fn unknown_files_are_refused() {
    let source = Arc::new(MemorySource::new(&b"not a picture"[..]));
    let result = open(source).map(|o| o.decoder);
    assert!(matches!(
        result,
        Err(DecodeError::Unsupported {
            format: FormatId::Unknown,
            ..
        })
    ));
}
