//! Compares decoded corpus files with the pictures that `golden/make.py` wrote.

use std::path::Path;
use std::sync::Arc;

use fm_core::{
    ByteSource, Cancel, ColorInfo, DecodeCtx, DecodeError, DecodeReq, Decoded, FormatId, Limits,
    MemorySource, Orientation, PixelBuf, PixelFormat, Quality, Size,
};
use fm_decode::{Opened, Prepared};
use fm_testkit::{Difference, ScriptedSource, compare, corpus, corpus_bytes, corpus_path, fnv1a};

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

/// The difference of the colours. Alpha has to be equal, or it would hide errors in the mean.
fn compare_colors(found: &[u8], expected: &[u8]) -> Difference {
    let split = |bytes: &[u8]| -> (Vec<u8>, Vec<u8>) {
        let pixels = bytes.as_chunks::<4>().0;
        let colors = pixels.iter().flat_map(|[r, g, b, _]| [*r, *g, *b]);
        (colors.collect(), pixels.iter().map(|p| p[3]).collect())
    };
    let ((found, found_alpha), (expected, expected_alpha)) = (split(found), split(expected));
    assert_eq!(found_alpha, expected_alpha, "alpha");
    compare(&found, &expected)
}

/// The pixels as RGBA with 8 bits, black where they are transparent.
fn rgba(pixels: &PixelBuf) -> Vec<u8> {
    let bytes = pixels.bytes();
    let mut rgba: Vec<u8> = match pixels.format {
        PixelFormat::Rgba8 => bytes.to_vec(),
        PixelFormat::Gray8 => bytes.iter().flat_map(|v| [*v, *v, *v, 255]).collect(),
        other => panic!("{other:?}"),
    };
    for pixel in rgba.as_chunks_mut::<4>().0 {
        if pixel[3] == 0 {
            *pixel = [0; 4];
        }
    }
    rgba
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
        let difference = compare_colors(found.base.bytes(), golden(reference).bytes());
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
        let difference = compare_colors(found.base.bytes(), golden(reference).bytes());
        assert!(difference.mean <= 2.0, "{name}: {difference:?}");
        assert!(difference.max <= 40, "{name}: {difference:?}");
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
    // The thumbnail was compressed on its own, so only a wrong block is far off everywhere.
    let difference = compare_colors(preview.base.bytes(), golden("b-2of8.png").bytes());
    assert!(difference.mean < 8.0, "{difference:?}");
    assert!(difference.max < 160, "{difference:?}");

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

/// The entries of `corpus/index.toml` as pairs of key and value.
fn index() -> Vec<Vec<(String, String)>> {
    let text = String::from_utf8(corpus_bytes("index.toml")).expect("text");
    let files = text.split("[[file]]").skip(1);
    let pair = |line: &str| {
        let (key, value) = line.split_once(" = ")?;
        Some((key.trim().into(), value.trim().trim_matches('"').into()))
    };
    files
        .map(|entry| entry.lines().filter_map(pair).collect())
        .collect()
}

fn value<'a>(entry: &'a [(String, String)], key: &str) -> Option<&'a str> {
    let found = entry.iter().find(|(name, _)| name == key);
    found.map(|(_, value)| value.as_str())
}

#[test]
fn headers_report_what_the_index_says() {
    let index = index();
    for entry in &index {
        let name = value(entry, "path").unwrap();
        let source: Arc<dyn ByteSource> = corpus(name);
        let opened = with_ctx(|ctx| fm_decode::open(&source, Some(name), ctx));
        let opened = opened.unwrap_or_else(|e| panic!("{name}: {e}"));
        let info = opened.reader.info();
        let number = |key: &str| value(entry, key).map(|v| v.parse::<u32>().unwrap());
        let format = format!("{:?}", info.format).to_lowercase();
        assert_eq!(Some(format.as_str()), value(entry, "format"), "{name}");
        assert_eq!(Some(info.size.width), number("width"), "{name}");
        assert_eq!(Some(info.size.height), number("height"), "{name}");
        let orientation = u32::from(info.orientation.exif());
        assert_eq!(Some(orientation), number("orientation"), "{name}");
        assert_eq!(info.pages, number("pages").unwrap_or(1), "{name}");
        if let Some(frames) = info.frames {
            assert_eq!(frames, number("frames").unwrap_or(1), "{name}");
        }
    }
    let listed: Vec<_> = index.iter().filter_map(|e| value(e, "path")).collect();
    for file in std::fs::read_dir(corpus_path("")).unwrap() {
        let file = file.unwrap();
        // The models have a folder of their own.
        if file.path().is_dir() {
            continue;
        }
        let name = file.file_name().into_string().unwrap();
        let is_picture = ![".toml", ".py", "attributes"]
            .iter()
            .any(|e| name.ends_with(e));
        assert!(!is_picture || listed.contains(&name.as_str()), "{name}");
    }
}

#[test]
fn lossless_files_are_exact() {
    for (reference, names) in [
        (
            "rgb.png",
            &[
                "rgb24.bmp",
                "rgb.tga",
                "rgb.ppm",
                "text.ppm",
                "rgb.qoi",
                "lossless.webp",
            ][..],
        ),
        (
            "rgba.png",
            &[
                "lossless-alpha.webp",
                "rgba.qoi",
                "rgba-rle.tga",
                "rgba32.bmp",
                "rgba.pam",
                "animated.webp",
            ],
        ),
        (
            "indexed.png",
            &[
                "indexed8.bmp",
                "rle8.bmp",
                "indexed-rle.tga",
                "still.gif",
                "animated.gif",
            ],
        ),
        ("gray.png", &["gray.pgm", "gray.tga"]),
        ("bits.png", &["bits.pbm", "bits1.bmp"]),
        ("icon.png", &["icon.ico", "icon-png.ico"]),
        ("transparent.png", &["transparent.gif"]),
    ] {
        let expected = rgba(&golden(reference));
        for name in names {
            let found = decode_named(name, DecodeReq::FULL).unwrap();
            let difference = compare(&rgba(&found.base), &expected);
            assert_eq!(difference.max, 0, "{name}: {difference:?}");
            // `Fit` gives small pictures in full.
            let fit = decode_named(name, DecodeReq::fit(Size::new(9, 9))).unwrap();
            assert_eq!(fit.quality, Quality::Full, "{name}");
        }
    }
}

/// Opens a corpus file with its name, which TGA needs.
fn decode_named(name: &str, req: DecodeReq) -> Result<Decoded, DecodeError> {
    let source: Arc<dyn ByteSource> = corpus(name);
    let mut opened = with_ctx(|ctx| fm_decode::open(&source, Some(name), ctx))?;
    with_ctx(|ctx| opened.reader.decode(&req, ctx))
}

#[test]
fn lossy_files_match_the_reference_decoders() {
    for (name, reference, max) in [
        ("odd.jpg", "odd.png", 2),
        ("adobe-rgb.jpg", "odd.png", 2),
        ("gray.jpg", "gray-jpg.png", 2),
        ("rgb.jpg", "rgb-jpg.png", 2),
        ("cmyk.jpg", "cmyk.png", 3),
        ("icc.jpg", "icc.png", 2),
        ("lossy.webp", "lossy.png", 2),
        ("turned.webp", "lossy.png", 2),
        ("lossy-alpha.webp", "lossy-alpha.png", 2),
        // The reference rounds the 5 and 6 bits down.
        ("rgb565.bmp", "rgb565.png", 1),
    ] {
        let found = decode_named(name, DecodeReq::FULL).unwrap();
        let expected = rgba(&golden(reference));
        let difference = compare_colors(&rgba(&found.base), &expected);
        assert!(difference.max <= max, "{name}: {difference:?}");
        assert!(difference.mean <= 0.6, "{name}: {difference:?}");
    }
}

#[test]
fn every_reduced_size_covers_odd_jpegs() {
    for name in ["odd.jpg", "gray.jpg", "rgb.jpg", "cmyk.jpg", "icc.jpg"] {
        let full = decode_named(name, DecodeReq::FULL).unwrap();
        let full_mean = mean(&rgba(&full.base));
        for eighths in 1..=8 {
            let area = Size::new((97 * eighths) / 8, (61 * eighths) / 8);
            let found = decode_named(name, DecodeReq::fit(area)).unwrap();
            let size = found.base.size();
            assert!(size.width >= area.width, "{name} {eighths}: {size:?}");
            assert_eq!(found.full_size, Size::new(97, 61));
            for (found, full) in mean(&rgba(&found.base)).iter().zip(&full_mean) {
                assert!((found - full).abs() < 6.0, "{name} at {eighths} eighths");
            }
        }
    }
}

/// The mean of red, green and blue.
fn mean(rgba: &[u8]) -> [f64; 3] {
    let pixels = rgba.as_chunks::<4>().0;
    [0, 1, 2].map(|channel| {
        let sum: f64 = pixels.iter().map(|p| f64::from(p[channel])).sum();
        sum / pixels.len() as f64
    })
}

#[test]
fn hdr_values_are_linear() {
    let found = decode_named("small.hdr", DecodeReq::FULL).unwrap();
    assert_eq!(found.base.format, PixelFormat::Rgba16F);
    // The values are all from 0 to 1, where halves have enough steps for 8 bits.
    let sample = |bytes: &[u8; 2]| {
        let bits = u32::from(u16::from_ne_bytes(*bytes));
        let value = if bits < 0x400 {
            0.0
        } else {
            f32::from_bits((bits << 13) + 0x3800_0000)
        };
        let curved = if value <= 0.003_130_8 {
            value * 12.92
        } else {
            1.055 * value.powf(1.0 / 2.4) - 0.055
        };
        (curved.clamp(0.0, 1.0) * 255.0).round() as u8
    };
    let bytes = found.base.bytes().as_chunks::<2>().0;
    let found: Vec<u8> = bytes.iter().map(sample).collect();
    let difference = compare_colors(&found, golden("hdr.png").bytes());
    assert!(difference.max <= 2, "{difference:?}");
}

#[test]
fn profiles_reach_the_picture() {
    for (name, assumed) in [("icc.jpg", false), ("turned.webp", false)] {
        let found = decode_named(name, DecodeReq::FULL).unwrap().base;
        assert!(matches!(found.color, ColorInfo::Icc { .. }), "{name}");
        assert_eq!(found.color_assumed, assumed, "{name}");
    }
    let adobe = decode_named("adobe-rgb.jpg", DecodeReq::FULL).unwrap().base;
    assert!(matches!(adobe.color, ColorInfo::Icc { .. }));
    assert!(!adobe.color_assumed);
    let plain = decode_named("odd.jpg", DecodeReq::FULL).unwrap().base;
    assert_eq!(plain.color, ColorInfo::Srgb);
    assert!(plain.color_assumed);
}

#[test]
fn the_index_of_a_jpeg_names_larger_previews() {
    let mut opened = open(corpus("mpf.jpg")).unwrap();
    let preview = with_ctx(|ctx| opened.reader.preview(640, ctx));
    let preview = preview.unwrap().unwrap();
    assert_eq!(preview.quality, Quality::Preview);
    assert_eq!(preview.base.size(), Size::new(320, 240));
    assert_eq!(preview.full_size, Size::new(640, 480));
    let expected = golden("mpf-preview.png");
    let difference = compare_colors(preview.base.bytes(), expected.bytes());
    assert!(difference.max <= 2, "{difference:?}");
}

#[test]
fn every_file_can_be_uploaded() {
    for entry in index() {
        let name = value(&entry, "path").unwrap();
        let found = decode_named(name, DecodeReq::FULL).unwrap().base;
        let prepared = Prepared::new(&found).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(!prepared.profile_ignored, "{name}");
    }
}

#[test]
fn icons_give_every_picture() {
    let mut opened = open(corpus("icon.ico")).unwrap();
    let mut page = |page| {
        let req = DecodeReq {
            page,
            ..DecodeReq::FULL
        };
        with_ctx(|ctx| opened.reader.decode(&req, ctx))
    };
    assert_eq!(page(0).unwrap().base.size(), Size::new(48, 48));
    assert_eq!(page(1).unwrap().base.size(), Size::new(16, 16));
    assert!(page(2).is_err());
}

#[test]
fn damaged_files_never_crash() {
    for entry in index() {
        let name = value(&entry, "path").unwrap();
        let bytes = corpus_bytes(name);
        // Every byte of the header counts, and 40 places in the rest.
        let step = bytes.len() / 40;
        let places = (0..64).chain((64..bytes.len()).step_by(step));
        for at in places {
            let cut = bytes[..at].to_vec();
            let mut changed = bytes.clone();
            changed[at] ^= 0x55;
            for file in [cut, changed] {
                for req in [DecodeReq::FULL, DecodeReq::fit(Size::new(100, 100))] {
                    let source: Arc<dyn ByteSource> = Arc::new(MemorySource::new(file.clone()));
                    let opened = with_ctx(|ctx| fm_decode::open(&source, Some(name), ctx));
                    let result = opened
                        .and_then(|mut opened| with_ctx(|ctx| opened.reader.decode(&req, ctx)));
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
