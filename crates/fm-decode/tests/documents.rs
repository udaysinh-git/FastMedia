//! Comic archives and PDF. The samples come from `corpus/documents/make.py`.
#![cfg(feature = "documents")]

use std::sync::Arc;

use fm_core::{
    ByteSource, Cancel, DecodeCtx, DecodeError, DecodeReq, FormatId, Limits, MemorySource, Size,
    Target,
};
use fm_decode::{Opened, decode_thumb};
use fm_testkit::{ScriptedSource, corpus_bytes};

fn with_ctx<T>(f: impl FnOnce(&DecodeCtx) -> T) -> T {
    let (cancel, limits) = (Cancel::new(), Limits::for_open());
    f(&DecodeCtx::new(&cancel, &limits))
}

fn sample(name: &str) -> Vec<u8> {
    corpus_bytes(&format!("documents/{name}"))
}

/// Without the name, so the content alone has to tell the format.
fn open(source: &Arc<dyn ByteSource>) -> Result<Opened, DecodeError> {
    with_ctx(|ctx| fm_decode::open(source, None, ctx))
}

fn in_memory(bytes: Vec<u8>) -> Arc<dyn ByteSource> {
    Arc::new(MemorySource::new(bytes))
}

/// Red at the top left, blue at the bottom right, yellow in the middle.
fn assert_scene(name: &str, pixels: &fm_core::PixelBuf) {
    let at = |u: f32, v: f32| {
        let x = (u * pixels.width as f32) as usize;
        let row = pixels.row((v * pixels.height as f32) as u32);
        [row[x * 4], row[x * 4 + 1], row[x * 4 + 2]]
    };
    let [r, g, b] = at(0.08, 0.08);
    assert!(r > 200 && g < 70 && b < 70, "{name}: top left {r} {g} {b}");
    let [r, g, b] = at(0.92, 0.92);
    assert!(
        r < 70 && g < 70 && b > 200,
        "{name}: bottom right {r} {g} {b}"
    );
    let [r, g, b] = at(0.5, 0.45);
    assert!(r > 200 && g > 190 && b < 110, "{name}: middle {r} {g} {b}");
}

/// The cover as a thumbnail, then every page, back and forth.
fn assert_pages(name: &str, format: FormatId, pages: &[Size]) {
    let source = in_memory(sample(name));
    let mut opened = open(&source).unwrap_or_else(|e| panic!("{name}: {e}"));
    let info = opened.reader.info();
    assert_eq!((info.format, info.pages), (format, pages.len() as u32));
    assert_eq!(info.full_size(), pages[0], "{name}");
    let thumb = with_ctx(|ctx| decode_thumb(&mut *opened.reader, 64, ctx));
    let thumb = thumb.unwrap_or_else(|e| panic!("{name}: {e}"));
    assert_eq!(thumb.pixels.size().long_edge(), 64, "{name}");
    assert_scene(name, &thumb.pixels);
    let back_and_forth = (0..pages.len()).chain((0..pages.len()).rev());
    for page in back_and_forth {
        let request = DecodeReq {
            page: page as u32,
            target: Target::Full,
        };
        let found = with_ctx(|ctx| {
            opened.reader.turn_to(page as u32, ctx)?;
            assert_eq!(opened.reader.info().full_size(), pages[page], "{name}");
            opened.reader.decode(&request, ctx)
        });
        let found = found.unwrap_or_else(|e| panic!("{name} {page}: {e}"));
        assert_eq!(found.full_size, pages[page], "{name}");
        assert_eq!(found.base.size(), pages[page], "{name}");
        if found.base.format == fm_core::PixelFormat::Rgba8 {
            assert_scene(name, &found.base);
        }
    }
    let after = with_ctx(|ctx| opened.reader.turn_to(pages.len() as u32, ctx));
    assert!(after.is_err(), "{name}");
}

const COMIC: [Size; 3] = [Size::new(160, 240), Size::new(180, 120), Size::new(60, 90)];

/// Files that end early or have wrong bytes give an error or a picture, and never a crash.
fn assert_survives(name: &str) {
    let good = sample(name);
    let mut files: Vec<Vec<u8>> = (1..8)
        .map(|parts| good[..good.len() * parts / 8].to_vec())
        .collect();
    for (from, step) in [(40, 7), (40, 31), (40, 101), (good.len() * 3 / 4, 13)] {
        let mut wrong = good.clone();
        for byte in wrong.iter_mut().skip(from).step_by(step) {
            *byte ^= 0x55;
        }
        files.push(wrong);
    }
    for file in files {
        let source = in_memory(file);
        let result = open(&source).and_then(|mut opened| {
            let thumb = with_ctx(|ctx| decode_thumb(&mut *opened.reader, 64, ctx));
            let next = with_ctx(|ctx| opened.reader.turn_to(1, ctx));
            assert!(!matches!(next, Err(DecodeError::Crashed)), "{name}");
            thumb
        });
        let is_crash = matches!(result, Err(DecodeError::Crashed));
        assert!(!is_crash, "{name}: a panic");
    }
}

#[test]
fn zip() {
    assert_pages("comic.cbz", FormatId::Zip, &COMIC);
    assert_survives("comic.cbz");
}

#[test]
fn rar() {
    for name in ["comic.cbr", "comic4.rar"] {
        assert_pages(name, FormatId::Rar, &COMIC);
        assert_survives(name);
    }
}

#[test]
fn seven_zip() {
    assert_pages("comic.cb7", FormatId::SevenZip, &COMIC);
    assert_survives("comic.cb7");
}

#[test]
fn tar() {
    assert_pages("comic.cbt", FormatId::Tar, &COMIC);
    assert_survives("comic.cbt");
}

#[test]
fn pdf() {
    let pages = [Size::new(1200, 1600), Size::new(1600, 1200)];
    assert_pages("pages.pdf", FormatId::Pdf, &pages);
    assert_survives("pages.pdf");
}

#[test]
fn a_page_of_a_pdf_is_drawn_at_the_wanted_size() {
    let source = in_memory(sample("pages.pdf"));
    let mut opened = open(&source).unwrap();
    let request = DecodeReq::fit(Size::new(500, 400));
    let small = with_ctx(|ctx| opened.reader.decode(&request, ctx)).unwrap();
    assert_eq!(small.base.size(), Size::new(300, 400));
    assert_eq!(small.full_size, Size::new(1200, 1600));
}

#[test]
fn a_password_is_told_from_damage() {
    for name in ["locked.cbz", "locked.cb7", "locked.pdf"] {
        let error = open(&in_memory(sample(name))).err();
        let is_locked = matches!(error, Some(DecodeError::NeedsPassword));
        assert!(is_locked, "{name}: {error:?}");
    }
}

#[test]
fn a_cover_needs_only_a_part_of_a_zip() {
    // As in front of an archive that unpacks itself.
    let mut file = vec![b'x'; 8 << 20];
    file[..4].copy_from_slice(b"PK\x03\x04");
    file.extend(sample("comic.cbz"));
    let scripted = Arc::new(ScriptedSource::new(file));
    let source: Arc<dyn ByteSource> = scripted.clone();
    let mut opened = open(&source).unwrap();
    with_ctx(|ctx| decode_thumb(&mut *opened.reader, 64, ctx)).unwrap();
    let read = scripted.bytes_read();
    assert!(read < 200_000, "{read} bytes");
}

#[test]
fn limits_and_cancel_hold_inside_an_archive() {
    for name in ["comic.cbz", "comic.cbr", "comic.cb7", "comic.cbt"] {
        let source = in_memory(sample(name));
        let cancel = Cancel::new();
        let mut limits = Limits::for_open();
        limits.max_output_bytes = 500;
        let small = fm_decode::open(&source, None, &DecodeCtx::new(&cancel, &limits)).err();
        let is_limit = matches!(small, Some(DecodeError::TooLarge { .. }));
        assert!(is_limit, "{name}: {small:?}");
        cancel.cancel();
        let stopped = fm_decode::open(&source, None, &DecodeCtx::new(&cancel, &limits)).err();
        let is_cancel = matches!(stopped, Some(DecodeError::Cancelled));
        assert!(is_cancel, "{name}: {stopped:?}");
    }
}
