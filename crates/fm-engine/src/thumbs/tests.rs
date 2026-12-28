use std::collections::HashSet;
use std::path::Path;
use std::sync::mpsc::channel;
use std::time::Duration;

use fm_core::{
    Demand, ListState, Location, Nav, PlaceId, SetSnapshot, Size, VPath, ViewId, VisibleRange,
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

/// Opens `folder` and waits for the thumbnail of every file. Returns their sizes by name.
fn make_all(folder: &Path, cache: &Path) -> Vec<(String, Option<Size>)> {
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
    engine.set_thumb_folder(cache);
    engine.set_folder_thumbs(fm_config::FolderThumbs::Composed, false);
    let gpu = HeadlessUploader::new(4096, 1 << 30);
    engine.gpu_ready(Arc::new(gpu.clone()));
    let at = Location {
        place: PlaceId::LOCAL,
        path: VPath::local(folder),
        member: None,
    };
    let view = FolderView::default();
    engine.send(Command::OpenFolder { at, view });

    let bucket = ThumbBucket::Px256;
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
        if !matches!(snapshot.state, ListState::Complete) || states.contains(&ThumbState::Pending) {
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
fn a_folder_of_pictures_yields_thumbnails() {
    let (folder, cache) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    for name in ["a.jpg", "b.jpg", "c.png", "rgb.qoi", "turned.webp"] {
        std::fs::write(folder.path().join(name), corpus_bytes(name)).unwrap();
    }
    std::fs::write(folder.path().join("broken.jpg"), b"no picture").unwrap();
    let first = make_all(folder.path(), cache.path());
    let size = |name: &str| first.iter().find(|(n, _)| n == name).unwrap().1;
    assert_eq!(first.len(), 6, "{first:?}");
    assert_eq!(size("a.jpg"), Some(Size::new(256, 192)));
    assert_eq!(size("b.jpg"), Some(Size::new(192, 256)), "turned by EXIF");
    assert_eq!(size("c.png"), Some(Size::new(256, 160)));
    assert!(size("rgb.qoi").is_some() && size("turned.webp").is_some());
    assert_eq!(size("broken.jpg"), None);

    let stored = || {
        let folders = std::fs::read_dir(cache.path()).unwrap().flatten();
        folders
            .flat_map(|f| std::fs::read_dir(f.path()).unwrap())
            .count()
    };
    assert_eq!(stored(), 5);
    assert_eq!(make_all(folder.path(), cache.path()), first);
    assert_eq!(stored(), 5);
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
        let demand = demand(rev, run.set, items, ThumbBucket::Px256);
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
        })
    };
    let next = step(first.thumbs.iter().map(done).collect());
    assert_eq!(started(&next), expected([508, 509, 510, 511]));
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
        let demand = demand(rev, run.set, items, ThumbBucket::Px256);
        Input::Demand(ViewId(1), Box::new(demand))
    };
    let first = step(vec![look(1, 100..120)]).thumbs;
    assert_eq!(
        first.len(),
        SLOW_JOBS,
        "a folder of films does not take every thread"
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
    assert!(many.width == 256 && many.height < many.width, "{many:?}");
}
