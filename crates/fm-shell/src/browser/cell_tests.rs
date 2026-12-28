//! A folder with a file for each text and mark. The pictures go to `target/gallery/`.

use std::path::Path;
use std::sync::Arc;

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;
use fm_core::{
    Alpha, Cancel, DecodeError, Demand, DemandMode, Nav, Orientation, PixelBuf, PixelFormat, Size,
    ThumbBucket, VisibleRange,
};
use fm_engine::{MediaPicture, MediaThumbs};
use fm_testkit::{corpus_path, uploader::HeadlessUploader};

use super::*;
use crate::browser;
use crate::screen::StripEnds;
use crate::sidebar::tests::{Shown, go, harness, save};
use crate::state::WindowState;

const PATIENCE: Duration = Duration::from_secs(30);

/// Says how long films and songs run, without a library.
struct Films;

impl MediaThumbs for Films {
    fn takes(&self, kind: MediaKind) -> bool {
        matches!(kind, MediaKind::Video | MediaKind::Audio)
    }

    fn make(
        &self,
        _: &Path,
        kind: MediaKind,
        _: u32,
        _: &Cancel,
    ) -> Result<MediaPicture, DecodeError> {
        let (size, seconds) = match kind {
            MediaKind::Video => (Size::new(320, 180), 4 * 60 + 12),
            _ => (Size::new(300, 300), 3 * 60 + 7),
        };
        Ok(MediaPicture {
            pixels: PixelBuf::new(PixelFormat::Rgba8, size, Alpha::Opaque)?,
            orientation: Orientation::Normal,
            full_size: size,
            duration: Some(Duration::from_secs(seconds)),
        })
    }
}

fn screen<'a>(shown: &'a Shown, window: &'a WindowState) -> ScreenCx<'a> {
    ScreenCx {
        textures: None,
        engine: &shown.engine,
        window,
        theme: &shown.theme,
        scale: 1.0,
        ends: StripEnds::default(),
        now: Instant::now(),
    }
}

/// How the cell of a file looks in cells with this edge.
fn seen(shown: &Shown, name: &str, edge: f32) -> CellLook {
    let set = browser::current(&shown.window, &shown.engine).expect("a folder");
    let items = (0..set.len()).filter_map(|at| set.item_at(at));
    let mut items = items.filter(|item| set.row(*item).is_some_and(|row| row.name == name));
    let item = items.next().expect(name);
    let mut look = look(&set, item, edge, 1.0, None);
    finish(&screen(shown, &shown.window), &set, item, edge, &mut look);
    look
}

fn wait(harness: &mut Harness<'static, Shown>, what: &str, is_there: impl Fn(&Shown) -> bool) {
    let start = Instant::now();
    while !is_there(harness.state()) {
        assert!(start.elapsed() < PATIENCE, "{what}");
        std::thread::sleep(Duration::from_millis(10));
        harness.run_steps(1);
    }
}

/// The window asks for the thumbnails after each frame, which the harness has not.
fn ask(shown: &Shown, rev: u64, bucket: ThumbBucket) {
    let Some(set) = browser::current(&shown.window, &shown.engine) else {
        return;
    };
    let demand = Demand {
        rev,
        mode: DemandMode::Browser,
        focus: Default::default(),
        canvas: Size::new(900, 640),
        nav: Nav::default(),
        visible: [VisibleRange {
            set: set.id,
            set_rev: set.rev,
            items: 0..set.len(),
            bucket,
        }]
        .into_iter()
        .collect(),
        media_playing: false,
    };
    shown.engine.set_demand(shown.window.view, demand);
}

#[test]
fn each_file_says_what_it_is() {
    let all = tempfile::Builder::new().prefix("cells").tempdir().unwrap();
    let at = |name: &str| all.path().join(name);
    std::fs::create_dir(at("Album")).unwrap();
    for name in ["1.txt", "2.txt", "3.txt"] {
        std::fs::write(at("Album").join(name), "a few words").unwrap();
    }
    for name in ["film.mp4", "song.mp3"] {
        std::fs::write(at(name), "read by nobody").unwrap();
    }
    std::fs::copy(corpus_path("documents/pages.pdf"), at("pages.pdf")).unwrap();
    std::fs::copy(
        corpus_path("a.jpg"),
        at("photo with a name that is long.jpg"),
    )
    .unwrap();
    std::fs::copy(corpus_path("photo.dng"), at("photo.dng")).unwrap();
    std::fs::write(at("damaged.jpg"), b"\xff\xd8\xff\xe0 no picture follows").unwrap();
    std::fs::copy(corpus_path("b.jpg"), at("cloud.jpg")).unwrap();
    // Only Windows lets a program mark a file as one that is elsewhere.
    #[cfg(windows)]
    {
        let mut mark = std::process::Command::new("attrib");
        assert!(
            mark.arg("+O")
                .arg(at("cloud.jpg"))
                .status()
                .unwrap()
                .success()
        );
    }

    let mut harness = harness();
    let shown = harness.state_mut();
    shown.engine.set_media_thumbs(Arc::new(Films));
    let uploader = HeadlessUploader::new(16_384, 64 << 20);
    shown.engine.gpu_ready(Arc::new(uploader));
    go(shown, all.path());
    wait(&mut harness, "the folder is listed", |shown| {
        browser::current(&shown.window, &shown.engine).is_some_and(|set| set.len() == 8)
    });
    // For both sizes of cells that are looked at below.
    for (rev, edge, bucket) in [
        (1, 160.0, ThumbBucket::Px160),
        (2, 208.0, ThumbBucket::Px320),
    ] {
        ask(harness.state(), rev, bucket);
        wait(&mut harness, "everything is known", |shown| {
            seen(shown, "film.mp4", edge).length.is_some()
                && seen(shown, "song.mp3", edge).length.is_some()
                && seen(shown, "damaged.jpg", edge).sign.is_some()
                && seen(shown, "photo.dng", edge).detail.is_some()
                && seen(shown, "Album", 160.0).badge.is_some()
        });
    }
    let shown = harness.state();
    let small = |name| seen(shown, name, 160.0);
    assert_eq!(small("film.mp4").length.as_deref(), Some("4:12"));
    assert_eq!(small("song.mp3").length.as_deref(), Some("3:07"));
    assert_eq!(small("pages.pdf").badge.as_deref(), Some("PDF"));
    assert_eq!(small("photo.dng").badge.as_deref(), Some("RAW"));
    assert_eq!(small("Album").badge.as_deref(), Some("3"));
    assert_eq!(small("damaged.jpg").sign, Some(icon::WARNING));
    assert_eq!(small("film.mp4").sign, None);
    #[cfg(windows)]
    assert_eq!(small("cloud.jpg").sign, Some(icon::CLOUD));
    let album = seen(shown, "Album", 208.0);
    assert_eq!(album.detail, Some(t!("cell-items", count = 3)));
    let to = |harness: &mut Harness<'static, Shown>, steps| {
        let window = &mut harness.state_mut().window;
        browser::resize(window, -9, None);
        browser::resize(window, steps, None);
        harness.run_steps(3);
    };
    to(&mut harness, 2);
    save("cells-small", &mut harness);

    // The card comes when the pointer has been still for a while.
    harness.get_by_label("damaged.jpg").hover();
    let start = Instant::now();
    while start.elapsed() < REST + Duration::from_millis(200) {
        harness.run_steps(1);
        std::thread::sleep(Duration::from_millis(20));
    }
    save("cells-card", &mut harness);
    let shown = harness.state();
    let set = browser::current(&shown.window, &shown.engine).unwrap();
    let over = shown.window.browser.parts.cell.over.as_ref().unwrap();
    let cx = screen(shown, &shown.window);
    let card = card(&cx, &shown.window.browser, &set, over.item).unwrap();
    assert_eq!(card.name, "damaged.jpg");
    assert_eq!(card.facts[0], t!("cell-damaged"));

    to(&mut harness, 3);
    save("cells-large", &mut harness);

    tune::CELL_SHAPE.set(1.0);
    let shown = harness.state();
    assert_eq!(seen(shown, "film.mp4", 208.0).size, [208.0; 2]);
    harness.run_steps(3);
    save("cells-square", &mut harness);
    tune::CELL_SHAPE.set(0.0);
}
