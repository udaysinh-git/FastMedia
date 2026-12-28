use std::collections::HashSet;
use std::path::Path;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

use fm_cache::{PackThumbs, Tier};
use fm_core::{
    Demand, ListState, Location, Nav, PlaceId, SetSnapshot, Size, Uploader, VPath, ViewId,
    VisibleRange,
};
use fm_testkit::corpus_bytes;
use fm_testkit::uploader::HeadlessUploader;
use smallvec::{SmallVec, smallvec};

use super::*;
use crate::core::{Input, Output};
use crate::fake::Files;
use crate::job::Outside;
use crate::{Command, Engine, EngineConfig, FolderView, OpId};

fn demand(rev: u64, set: SetId, items: std::ops::Range<usize>, bucket: ThumbBucket) -> Demand {
    Demand {
        rev,
        mode: DemandMode::Browser,
        focus: SmallVec::new(),
        canvas: Size::new(1000, 800),
        nav: Nav::default(),
        visible: smallvec![VisibleRange {
            set,
            set_rev: 0,
            items,
            bucket,
        }],
        media_playing: false,
    }
}

fn location(path: &Path) -> Location {
    Location {
        place: PlaceId::LOCAL,
        path: VPath::local(path),
        member: None,
    }
}

/// Opens `folder` and waits for the thumbnail of every file. Returns their sizes by name.
fn make_all(folder: &Path, cache: &Path) -> Vec<(String, Option<Size>)> {
    make_kinds(folder, cache, ThumbKinds::default())
}

fn make_kinds(folder: &Path, cache: &Path, kinds: ThumbKinds) -> Vec<(String, Option<Size>)> {
    let (wake, woken) = channel();
    let config = EngineConfig {
        canvas: Size::new(1000, 800),
        cache_bytes: Some(64 << 20),
    };
    let wake = move || {
        // The test may have ended.
        let _ = wake.send(());
    };
    let engine = Engine::start(config, Arc::new(wake));
    engine.set_thumb_folder(cache, u64::MAX);
    engine.set_folder_thumbs(fm_config::FolderThumbs::Composed, false);
    engine.set_thumb_kinds(kinds);
    let gpu = HeadlessUploader::new(4096, 1 << 30);
    engine.gpu_ready(Arc::new(gpu.clone()));
    let at = location(folder);
    let view = FolderView::default();
    engine.send(Command::OpenFolder {
        at,
        view,
        first: None,
    });

    let bucket = ThumbBucket::Px320;
    let mut events = Vec::new();
    let mut asked = 0;
    loop {
        woken
            .recv_timeout(Duration::from_secs(60))
            .expect("the engine says no more");
        engine.drain(&mut events);
        let set = events.iter().find_map(|event| match event {
            Event::SetOpened { set, .. } => Some(*set),
            _ => None,
        });
        let Some(snapshot) = set.and_then(|set| engine.snapshot(set)) else {
            continue;
        };
        if snapshot.rev > asked {
            asked = snapshot.rev;
            let demand = demand(asked, snapshot.id, 0..snapshot.len(), bucket);
            engine.set_demand(ViewId(1), demand);
        }
        let items: Vec<ItemId> = (0..snapshot.len())
            .filter_map(|at| snapshot.item_at(at))
            .collect();
        let states: Vec<ThumbState> = items.iter().map(|i| engine.thumb(*i, bucket)).collect();
        // The preview of a camera comes first.
        let waits = |state: &ThumbState| match state {
            ThumbState::Pending => true,
            ThumbState::Ready(key) => key.stage != SurfaceStage::Thumb(bucket),
            ThumbState::Failed => false,
        };
        if !matches!(snapshot.state, ListState::Complete) || states.iter().any(waits) {
            continue;
        }
        let size = |state| match state {
            ThumbState::Ready(key) => gpu.texture(&key).map(|texture| texture.desc.size),
            _ => None,
        };
        let name = |item| snapshot.row(item).unwrap().name.to_owned();
        let sizes = items
            .into_iter()
            .zip(states)
            .map(|(item, state)| (name(item), size(state)));
        let sizes = sizes.collect();
        // The last thumbnails may still be on their way to the disk.
        engine.shutdown(Duration::from_secs(60));
        return sizes;
    }
}

#[test]
fn a_kind_that_is_off_has_no_thumbnails() {
    let (folder, cache) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    std::fs::write(folder.path().join("a.jpg"), corpus_bytes("a.jpg")).unwrap();
    let kinds = ThumbKinds {
        pictures: false,
        ..ThumbKinds::default()
    };
    assert_eq!(make_kinds(folder.path(), cache.path(), kinds)[0].1, None);
    let all = make_all(folder.path(), cache.path());
    assert!(all[0].1.is_some());
}

#[test]
fn a_folder_of_pictures_yields_thumbnails() {
    let (folder, cache) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    for name in ["a.jpg", "b.jpg", "c.png", "rgb.qoi", "turned.webp"] {
        std::fs::write(folder.path().join(name), corpus_bytes(name)).unwrap();
    }
    std::fs::write(folder.path().join("broken.jpg"), b"no picture").unwrap();
    let first = make_all(folder.path(), cache.path());
    let size = |name: &str| first.iter().find(|(n, _)| n == name).unwrap().1;
    assert_eq!(first.len(), 6, "{first:?}");
    assert_eq!(size("a.jpg"), Some(Size::new(320, 240)));
    assert_eq!(size("b.jpg"), Some(Size::new(240, 320)), "turned by EXIF");
    assert_eq!(size("c.png"), Some(Size::new(320, 200)));
    assert!(size("rgb.qoi").is_some() && size("turned.webp").is_some());
    assert_eq!(size("broken.jpg"), None);

    let stored = || {
        let store = PackThumbs::new(cache.path(), u64::MAX);
        let known = store.known(&location(folder.path())).unwrap();
        for (name, thumb) in known.iter() {
            assert!(thumb.tiny.is_some(), "{name:?}");
        }
        let shape = known.get(b"b.jpg").map(|thumb| thumb.full_size);
        assert_eq!(shape, Some(Size::new(480, 640)));
        known.len()
    };
    assert_eq!(stored(), 5);
    assert_eq!(make_all(folder.path(), cache.path()), first);
    assert_eq!(stored(), 5);
}

/// Loads a screen of thumbnails that are in the store, and does the same work in the way before
/// it: one QOI file for each, decoded and made smaller. CI keeps the times.
#[test]
fn a_warm_screen_is_read_and_not_made() {
    let (folder, cache) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let path = |n: u32| folder.path().join(format!("{n:02}.jpg"));
    for n in 0..54 {
        std::fs::write(path(n), corpus_bytes("a.jpg")).unwrap();
    }
    let start = Instant::now();
    assert_eq!(make_all(folder.path(), cache.path()).len(), 54);
    let cold = start.elapsed();
    let start = Instant::now();
    make_all(folder.path(), cache.path());
    let warm = start.elapsed();

    let gpu = HeadlessUploader::new(4096, 1 << 30);
    let store = PackThumbs::new(cache.path(), u64::MAX);
    let files: Vec<(Location, Version)> = (0..54)
        .map(|n| {
            let source = fm_vfs::open_local(&location(&path(n)), u64::MAX, &Cancel::new());
            (location(&path(n)), source.unwrap().version().clone())
        })
        .collect();
    let before = store.disk_work();
    let desc = |n: usize, size, format| fm_core::TextureDesc {
        key: SurfaceKey {
            source: fm_core::SourceKey([n as u8; 16]),
            page: 0,
            stage: fm_core::SurfaceStage::Thumb(ThumbBucket::Px320),
        },
        size,
        format,
        alpha: fm_core::TextureAlpha::Opaque,
        to_working: [[0.0; 3]; 3],
        mips: false,
        class: fm_core::TextureClass::Thumb,
    };
    let start = Instant::now();
    let known = store.known(&location(folder.path())).unwrap();
    for (n, (file, version)) in files.iter().enumerate() {
        let stored = store.get(file, version, Tier::Px320).unwrap();
        let desc = desc(n, stored.size, fm_core::UploadFormat::Bc7Srgb);
        let mut lease = gpu.begin(&desc).unwrap();
        lease.write(0, &stored.blocks, &Cancel::new()).unwrap();
        lease.finish().unwrap();
    }
    let new = start.elapsed();
    assert_eq!(known.len(), 54);
    let work = store.disk_work();
    let (opens, reads) = (work.opens - before.opens, work.reads - before.reads);
    // The lock, the index, the tiny pictures and one tier.
    assert!(opens <= 4 && reads <= 12, "{work:?}");

    let old = tempfile::tempdir().unwrap();
    let limits = fm_core::Limits::for_thumbnail();
    let cancel = Cancel::new();
    let ctx = fm_core::DecodeCtx::new(&cancel, &limits);
    let stored = store.get(&files[0].0, &files[0].1, Tier::Px320).unwrap();
    let pixels = fm_decode::thumb_pixels(&stored.blocks, stored.size, false).unwrap();
    for n in 0..54 {
        let file = fm_decode::pack_thumb(&pixels);
        std::fs::write(old.path().join(n.to_string()), file).unwrap();
    }
    let gpu = HeadlessUploader::new(4096, 1 << 30);
    let start = Instant::now();
    for n in 0..54 {
        let file = std::fs::read(old.path().join(n.to_string())).unwrap();
        let pixels = fm_decode::unpack_thumb(file, &ctx).unwrap();
        let small = fm_decode::shrink_thumb(&pixels, 256, &ctx).unwrap();
        let prepared = fm_decode::Prepared::new(&small).unwrap();
        let mut lease = gpu.begin(&desc(n, small.size(), prepared.format)).unwrap();
        prepared.write(&small, &mut *lease, &cancel).unwrap();
        lease.finish().unwrap();
    }
    let before = start.elapsed();
    let report = format!(
        "54 thumbnails of 320, one thread\n\
         one QOI file each, without the half size: {before:?}, 54 opens\n\
         pack: {new:?}, {opens} opens, {reads} reads, {} KB\n\
         the engine with a new store: {cold:?}, with a full one: {warm:?}\n",
        work.bytes / 1024
    );
    let gallery = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/gallery");
    std::fs::create_dir_all(&gallery).unwrap();
    std::fs::write(gallery.join("warm-screen.txt"), &report).unwrap();
    assert!(new < before, "{report}");
}

struct NoDisk;

impl Outside for NoDisk {}

#[test]
fn rows_that_were_scrolled_past_are_cancelled() {
    let config = Size::new(1000, 800);
    let mut core = Core::new(config, Some(1 << 20), 4, Arc::new(NoDisk));
    let mut step = |inputs: Vec<Input>| core.step(Duration::ZERO, inputs);
    let names: Vec<String> = (0..1000).map(|i| format!("{i}.jpg")).collect();
    let files = Files::of(0, &names);
    let command = Command::OpenFolder {
        at: files.files[0].0.clone(),
        view: FolderView::default(),
        first: None,
    };
    let (run, ..) = step(vec![Input::Command(OpId(1), command)]).lists.remove(0);
    let listed: SetSnapshot = files.snapshot(run.set, 2, ListState::Complete);
    let gpu = HeadlessUploader::new(4096, 1 << 30);
    step(vec![
        Input::Listed(run, listed),
        Input::ListEnded(run, Ok(())),
        Input::Gpu(Arc::new(gpu)),
    ]);
    let look = |rev, items| {
        let demand = demand(rev, run.set, items, ThumbBucket::Px320);
        Input::Demand(ViewId(1), Box::new(demand))
    };
    let started = |out: &Output| -> HashSet<String> {
        let name = |job: &ThumbJob| job.location.path.to_string_lossy().into_owned();
        out.thumbs.iter().map(|(_, job)| name(job)).collect()
    };
    let expected = |numbers: [u32; 4]| numbers.map(|n| format!("folder/{n}.jpg")).into();

    let first = step(vec![look(1, 100..120)]);
    assert_eq!(started(&first), expected([108, 109, 110, 111]));
    // Rows that are still near go on.
    step(vec![look(2, 104..124)]);
    assert!(
        first
            .thumbs
            .iter()
            .all(|(_, job)| !job.cancel.is_cancelled())
    );

    let none = step(vec![look(3, 500..520)]);
    assert!(
        first
            .thumbs
            .iter()
            .all(|(_, job)| job.cancel.is_cancelled())
    );
    assert!(none.thumbs.is_empty(), "every thread is still at work");
    let done = |(_, job): &(usize, ThumbJob)| {
        Input::ThumbDone(ThumbDone {
            job: job.id,
            outcome: ThumbOutcome::Cancelled,
            duration: None,
            facts: Default::default(),
            more: Vec::new(),
        })
    };
    let next = step(first.thumbs.iter().map(done).collect());
    assert_eq!(started(&next), expected([508, 509, 510, 511]));
}

#[test]
fn a_thread_that_hangs_gets_a_successor() {
    let canvas = Size::new(1000, 800);
    let mut core = Core::new(canvas, Some(1 << 20), 4, Arc::new(NoDisk));
    let files = Files::of(0, &["0.jpg".to_owned()]);
    let command = Command::OpenFolder {
        at: files.files[0].0.clone(),
        view: FolderView::default(),
        first: None,
    };
    let out = core.step(Duration::ZERO, vec![Input::Command(OpId(1), command)]);
    let run = out.lists[0].0;
    let demand = demand(1, run.set, 0..1, ThumbBucket::Px320);
    let out = core.step(
        Duration::ZERO,
        vec![
            Input::Listed(run, files.snapshot(run.set, 2, ListState::Complete)),
            Input::ListEnded(run, Ok(())),
            Input::Gpu(Arc::new(HeadlessUploader::new(4096, 1 << 30))),
            Input::Demand(ViewId(1), Box::new(demand)),
        ],
    );
    let (slot, job) = &out.thumbs[0];
    let out = core.step(STUCK - Duration::from_millis(1), vec![]);
    assert!(out.abandoned.is_empty());
    assert!(core.timer().is_some_and(|timer| timer <= STUCK));
    let out = core.step(STUCK, vec![]);
    assert_eq!(out.abandoned, [*slot]);
    assert!(job.cancel.is_cancelled());
    // It would only hang again.
    assert!(out.thumbs.is_empty());
    let out = core.step(STUCK * 3, vec![]);
    assert!(out.abandoned.is_empty() && out.thumbs.is_empty());
}

struct NoFilms;

impl MediaThumbs for NoFilms {
    fn takes(&self, kind: MediaKind) -> bool {
        kind == MediaKind::Video
    }

    fn make(
        &self,
        _: &Path,
        _: MediaKind,
        _: u32,
        _: &Cancel,
    ) -> Result<crate::MediaPicture, fm_core::DecodeError> {
        Err(fm_core::DecodeError::Cancelled)
    }
}

#[test]
fn films_that_were_scrolled_past_are_cancelled() {
    let canvas = Size::new(1000, 800);
    let mut core = Core::new(canvas, Some(1 << 20), 4, Arc::new(NoDisk));
    let mut step = |inputs: Vec<Input>| core.step(Duration::ZERO, inputs);
    let names: Vec<String> = (0..1000).map(|i| format!("{i}.mp4")).collect();
    let files = Files::of(0, &names);
    let command = Command::OpenFolder {
        at: files.files[0].0.clone(),
        view: FolderView::default(),
        first: None,
    };
    let (run, ..) = step(vec![Input::Command(OpId(1), command)]).lists.remove(0);
    let listed: SetSnapshot = files.snapshot(run.set, 2, ListState::Complete);
    step(vec![
        Input::MediaThumbs(Arc::new(NoFilms)),
        Input::Listed(run, listed),
        Input::ListEnded(run, Ok(())),
        Input::Gpu(Arc::new(HeadlessUploader::new(4096, 1 << 30))),
    ]);
    let look = |rev, items| {
        let demand = demand(rev, run.set, items, ThumbBucket::Px320);
        Input::Demand(ViewId(1), Box::new(demand))
    };
    let first = step(vec![look(1, 100..120)]).thumbs;
    assert_eq!(
        first.len(),
        3,
        "films leave one of four slots to the pictures"
    );
    let is_film = |job: &ThumbJob| matches!(job.maker, Maker::Media(..));
    assert!(first.iter().all(|(_, job)| is_film(job)));
    let next = step(vec![look(2, 500..520)]).thumbs;
    assert!(first.iter().all(|(_, job)| job.cancel.is_cancelled()));
    assert!(next.is_empty(), "the workers have not come back yet");
}

#[test]
fn folders_show_what_is_in_them() {
    let (folder, cache) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let inside = |folder_name: &str, files: &[(&str, &str)]| {
        let path = folder.path().join(folder_name);
        std::fs::create_dir(&path).unwrap();
        for (name, from) in files {
            std::fs::write(path.join(name), corpus_bytes(from)).unwrap();
        }
    };
    inside("empty", &[]);
    inside("damaged", &[]);
    std::fs::write(folder.path().join("damaged/a.jpg"), b"no picture").unwrap();
    inside("covered", &[("Cover.jpg", "b.jpg"), ("a.jpg", "a.jpg")]);
    inside(
        "many",
        &[("1.jpg", "a.jpg"), ("2.jpg", "b.jpg"), ("3.png", "c.png")],
    );
    let made = make_all(folder.path(), cache.path());
    let size = |name: &str| made.iter().find(|(n, _)| n == name).unwrap().1;
    assert_eq!(size("empty"), None);
    let cover = size("covered").expect("the cover");
    assert!(
        cover.height > cover.width,
        "{cover:?}, the cover stands upright"
    );
    let many = size("many").expect("a tile");
    assert!(many.width == 320 && many.height < many.width, "{many:?}");
    // The next start does not look into the empty one again, but it does into one with files that
    // could not be read.
    let store = PackThumbs::new(cache.path(), u64::MAX);
    let known = store.known(&location(folder.path())).unwrap();
    assert!(known.get(b"empty").is_some_and(|thumb| thumb.is_nothing));
    assert!(known.get(b"many").is_some_and(|thumb| !thumb.is_nothing));
    assert!(known.get(b"damaged").is_none());
}

#[test]
fn a_cover_behind_many_files_is_found() {
    let (folder, cache) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let path = folder.path().join("inside");
    std::fs::create_dir(&path).unwrap();
    for n in 0..600 {
        std::fs::write(path.join(format!("a{n}.txt")), b"").unwrap();
    }
    std::fs::write(path.join("folder.jpg"), corpus_bytes("b.jpg")).unwrap();
    let made = make_all(folder.path(), cache.path());
    assert!(made[0].1.is_some());
}

/// Needs no store and no refresh.
#[test]
fn a_file_that_comes_from_the_cloud_gets_its_thumbnail() {
    let mut files = Files::of(0, &["a.jpg".into(), "b.jpg".into()]);
    files.in_cloud.insert(0);
    let mut core = Core::new(Size::new(1000, 800), Some(1 << 20), 4, Arc::new(NoDisk));
    let command = Command::OpenFolder {
        at: location(Path::new("folder")),
        view: FolderView::default(),
        first: None,
    };
    let mut step = |inputs: Vec<Input>| core.step(Duration::ZERO, inputs);
    let (run, ..) = step(vec![Input::Command(OpId(1), command)]).lists.remove(0);
    let listed = files.clone().snapshot(run.set, 2, ListState::Complete);
    let gpu = HeadlessUploader::new(4096, 1 << 30);
    let look = demand(1, run.set, 0..2, ThumbBucket::Px160);
    let out = step(vec![
        Input::Listed(run, listed),
        Input::Gpu(Arc::new(gpu)),
        Input::Demand(ViewId(1), Box::new(look)),
    ]);
    let slots = |out: &Output| -> Vec<u32> {
        let jobs = out.thumbs.iter();
        jobs.map(|(_, job)| {
            if job.location == files.files[0].0 {
                0
            } else {
                1
            }
        })
        .collect()
    };
    assert_eq!(slots(&out), [1], "nobody has asked for a download");
    let mut here = files.clone();
    here.in_cloud.clear();
    let listed = here.snapshot(run.set, 3, ListState::Complete);
    let out = step(vec![Input::Listed(run, listed)]);
    assert_eq!(slots(&out), [0]);
}

/// A folder of 100 pictures that is in the store, opened with the cells of its first screen.
struct Opening {
    core: Core,
    out: Output,
    front: crate::front::Front,
    events: Vec<Event>,
    files: Files,
    gpu: HeadlessUploader,
    _cache: tempfile::TempDir,
}

fn opening() -> Opening {
    let cache = tempfile::tempdir().unwrap();
    let names: Vec<String> = (0..100).map(|i| format!("{i}.jpg")).collect();
    let files = Files::of(0, &names);
    let store = PackThumbs::new(cache.path(), u64::MAX);
    for (slot, (file, _)) in (0..).zip(&files.files) {
        let version = fm_core::StoreView::version(&files, slot).unwrap();
        let thumb = fm_cache::NewThumb {
            full_size: Size::new(6000, 4000),
            duration: None,
            has_alpha: false,
            average: [slot as u8; 4],
            tiny: &[slot as u8; 512],
            levels: &[(Tier::Px160, Size::new(4, 4), &[0; 16])],
        };
        store.put(file, &version, &thumb);
    }
    let gpu = HeadlessUploader::new(4096, 1 << 30);
    let canvas = Size::new(1000, 800);
    let mut core = Core::new(canvas, Some(1 << 20), 4, Arc::new(NoDisk));
    let command = Command::OpenFolder {
        at: location(Path::new("folder")),
        view: FolderView::default(),
        first: Some(fm_core::FirstScreen {
            items: 10..20,
            bucket: ThumbBucket::Px160,
        }),
    };
    let out = core.step(
        Duration::ZERO,
        [
            Input::ThumbStore(Arc::new(store)),
            Input::Gpu(Arc::new(gpu.clone())),
            Input::Command(OpId(1), command),
        ],
    );
    Opening {
        core,
        out,
        front: crate::front::Front::default(),
        events: Vec::new(),
        files,
        gpu,
        _cache: cache,
    }
}

impl Opening {
    fn step(&mut self, now: u64, inputs: Vec<Input>) -> Output {
        let mut out = self.core.step(Duration::from_millis(now), inputs);
        for batch in &out.tiny {
            batch.upload();
        }
        let changes = std::mem::take(&mut out.changes);
        changes.deliver(&mut self.front, &mut self.events);
        out
    }

    fn list(&mut self) -> Output {
        let (run, ..) = self.out.lists.remove(0);
        let listed = self.files.clone();
        let listed = listed.snapshot(run.set, 2, ListState::Complete);
        self.step(1, vec![Input::Listed(run, listed)])
    }

    fn is_open(&self) -> bool {
        let is_it = |event: &Event| matches!(event, Event::SetOpened { .. });
        self.events.iter().any(is_it)
    }
}

#[test]
fn a_known_folder_opens_with_shapes_and_tiny_pictures() {
    let mut opening = opening();
    let (set, folder, store) = opening.out.known.remove(0);
    let listed = opening.list();
    assert!(listed.thumbs.is_empty(), "the store may have them");
    assert!(!opening.is_open(), "the index is about to come");

    let known = store.known(&folder);
    let out = opening.step(2, vec![Input::Known(set, known)]);
    let first = &out.thumbs[0].1.location.path;
    assert!(first.to_string_lossy().ends_with("15.jpg"), "{first:?}");
    assert_eq!(out.tiny[0].pictures.len(), 100);
    assert!(!opening.is_open(), "the sharp pictures are about to come");
    opening.step(12, Vec::new());
    assert!(opening.is_open());
    let item = ItemId { set, slot: 10 };
    let hint = opening.front.hint(item, ThumbBucket::Px160).unwrap();
    assert_eq!(hint.size, Size::new(4, 4));
    let other = opening.front.hint(item, ThumbBucket::Px320).unwrap();
    assert_eq!(other.size, Size::new(6000, 4000));
    assert_eq!(out.tiny[0].pictures[0].0.key, hint.tiny.unwrap());
    let texture = opening.gpu.texture(&hint.tiny.unwrap()).unwrap();
    assert_eq!(*texture.rows, [10; 512]);
    // Nothing is sent twice.
    let demand = demand(1, set, 11..21, ThumbBucket::Px160);
    let out = opening.step(13, vec![Input::Demand(ViewId(1), Box::new(demand))]);
    assert!(out.tiny.is_empty());
}

#[test]
fn a_known_folder_opens_with_sharp_pictures_when_they_are_quick() {
    let mut opening = opening();
    let (set, folder, store) = opening.out.known.remove(0);
    opening.step(1, vec![Input::Known(set, store.known(&folder))]);
    let mut jobs = opening.list().thumbs;
    assert!(!jobs.is_empty() && !opening.is_open());
    let mut read = HashSet::new();
    let (mut rounds, mut now) = (0, 3);
    while !jobs.is_empty() {
        rounds += 1;
        assert!(rounds < 100, "it reads for ever");
        let mut inputs = Vec::new();
        for (_, job) in &jobs {
            let Maker::Stored(files) = &job.maker else {
                panic!("a file is opened");
            };
            for file in files {
                assert!(read.insert(file.wanted), "read twice");
            }
            let done = super::stored::run(job, files);
            inputs.push(Input::ThumbDone(done));
        }
        jobs = opening.step(now, inputs).thumbs;
        if jobs.is_empty() && now == 3 {
            // The rows further away are read when the screen has been complete for a while.
            assert!(read.len() < 100);
            now = 300;
            jobs = opening.step(now, Vec::new()).thumbs;
        }
        if rounds == 1 {
            assert!(opening.is_open());
            for slot in 10..20 {
                let state = opening
                    .front
                    .thumb(ItemId { set, slot }, ThumbBucket::Px160);
                assert!(matches!(state, ThumbState::Ready(_)));
            }
        }
    }
    assert_eq!(read.len(), 100, "the folder is small enough for the GPU");
    // Those beside the screen come without a word.
    opening.events.clear();
    opening.step(301, Vec::new());
    assert!(opening.events.is_empty());
    let demand = demand(1, set, 90..100, ThumbBucket::Px160);
    opening.step(5, vec![Input::Demand(ViewId(1), Box::new(demand))]);
    assert!(matches!(opening.events[..], [Event::ThumbsReady { .. }]));
}

#[test]
fn a_fling_opens_no_files() {
    let names: Vec<String> = (0..5000).map(|i| format!("{i}.jpg")).collect();
    let files = Files::of(0, &names);
    let canvas = Size::new(1000, 800);
    let mut core = Core::new(canvas, Some(1 << 20), 4, Arc::new(NoDisk));
    let command = Command::OpenFolder {
        at: files.files[0].0.clone(),
        view: FolderView::default(),
        first: None,
    };
    let mut step = |inputs: Vec<Input>| core.step(Duration::ZERO, inputs);
    let (run, ..) = step(vec![Input::Command(OpId(1), command)]).lists.remove(0);
    let listed = files.snapshot(run.set, 2, ListState::Complete);
    let gpu = HeadlessUploader::new(4096, 1 << 30);
    step(vec![Input::Listed(run, listed), Input::Gpu(Arc::new(gpu))]);
    let mut look = |rev: u64, start: usize, items_per_second: f32, held: bool| {
        let mut demand = demand(rev, run.set, start..start + 50, ThumbBucket::Px320);
        demand.nav = Nav {
            direction: Direction::Forward,
            items_per_second,
            held,
        };
        step(vec![Input::Demand(ViewId(1), Box::new(demand))]).thumbs
    };
    for (rev, start) in (1..).zip((0..4900).step_by(50)) {
        assert!(look(rev, start, 5000.0, true).is_empty());
    }
    // It becomes slower, and the first ones are made where it is going to stop.
    let landing = look(1000, 4000, 150.0, false);
    let names = |jobs: &[(usize, ThumbJob)]| -> Vec<u32> {
        let name = |job: &ThumbJob| job.location.path.to_string_lossy().into_owned();
        let number = |name: String| name["folder/".len()..name.len() - 4].parse().unwrap();
        jobs.iter().map(|(_, job)| number(name(job))).collect()
    };
    assert_eq!(names(&landing), [4040, 4039, 4041, 4038]);
}

#[test]
fn a_folder_does_not_wait_long_for_the_store() {
    let mut opening = opening();
    // No file is opened either, since the store may have its picture.
    assert!(opening.list().thumbs.is_empty());
    assert!(!opening.is_open());
    let timer = opening.core.timer().unwrap();
    assert!(timer < Duration::from_millis(20));
    opening.step(timer.as_millis() as u64, Vec::new());
    assert!(opening.is_open());
}

#[test]
fn a_changed_file_does_not_show_its_old_picture() {
    let mut opening = opening();
    opening.files.changed.insert(3, 7);
    // A file of a folder below.
    opening.files.files[4].0.path = VPath::local("folder/below/4.jpg");
    let (set, folder, store) = opening.out.known.remove(0);
    opening.list();
    opening.step(2, vec![Input::Known(set, store.known(&folder))]);
    // The first screen has had its time to come from the store.
    opening.step(20, Vec::new());
    let hint = |slot| opening.front.hint(ItemId { set, slot }, ThumbBucket::Px160);
    assert!(hint(5).is_some());
    assert_eq!(hint(3), None);
    assert_eq!(hint(4), None);
}

/// The start of a large photo shows its preview, and the photo itself follows.
#[test]
fn a_photo_of_many_megabytes_does_not_stay_a_preview() {
    let (folder, cache) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let mut photo = corpus_bytes("b.jpg");
    photo.resize(9 << 20, 0);
    std::fs::write(folder.path().join("large.jpg"), photo).unwrap();
    let made = make_all(folder.path(), cache.path());
    assert_eq!(made, [("large.jpg".into(), Some(Size::new(240, 320)))]);
}
