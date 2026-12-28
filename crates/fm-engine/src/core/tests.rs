//! The scheduler under a simulated clock. Fake decoders take a fixed time for each stage.

use std::sync::Arc;
use std::time::Duration;

use fm_core::{
    Alpha, Cancel, DecodeError, Decoded, Direction, FormatId, ItemId, ListState, Location,
    Orientation, PixelBuf, PixelFormat, Quality, Size, SourceKey, SurfaceKey, SurfaceStage,
    TextureAlpha, TextureClass, TextureDesc, UploadError, UploadFormat, Uploader, Version,
    VfsErrorKind,
};
use fm_testkit::uploader::HeadlessUploader;

use super::*;
use crate::Event;
use crate::SetChange;
use crate::fake::Files;
use crate::front::Front;
use crate::job::{Header, Made, Outcome, Outside, Upload, Work};

const CANVAS: Size = Size::new(1500, 960);
/// Bytes of a decoded picture as the cache counts them.
const PICTURE: u64 = 10;
/// Bytes of the texture of a fake picture, 2 x 2 pixels.
const TEXTURE: u64 = 16;

const fn ms(value: u64) -> Duration {
    Duration::from_millis(value)
}

struct NoDisk;

impl Outside for NoDisk {
    fn known_files(&self, set: SetId, files: &[Location]) -> SetSnapshot {
        Files::new(files).snapshot(set, 1, ListState::Listing { found: 0 })
    }
}

/// What the fake decoder makes of a file.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum Fate {
    Fine,
    NoPreview,
    /// The first half is there.
    CutOff,
    Fails,
    /// Never looks at its cancel token and never ends.
    Hangs,
}

struct Sim {
    core: Core,
    now: Duration,
    set: SetId,
    running: Vec<(Duration, usize, Job)>,
    /// Every job that was started, for example `fit 3`.
    log: Vec<String>,
    abandoned: Vec<usize>,
    lists: Vec<(Run, ListRequest, Cancel)>,
    arrange: Vec<(Run, Arc<SetSnapshot>, FolderView)>,
    front: Front,
    events: Vec<Event>,
    fates: HashMap<String, Fate>,
    versions: HashMap<String, i64>,
    demand: Demand,
}

impl Sim {
    /// Two general threads and no set yet.
    fn empty(cache: u64) -> Self {
        Self {
            core: Core::new(CANVAS, Some(cache), 2, Arc::new(NoDisk)),
            now: Duration::ZERO,
            set: SetId(0),
            running: Vec::new(),
            log: Vec::new(),
            abandoned: Vec::new(),
            lists: Vec::new(),
            arrange: Vec::new(),
            front: Front::default(),
            events: Vec::new(),
            fates: HashMap::new(),
            versions: HashMap::new(),
            demand: Demand {
                rev: 0,
                mode: DemandMode::Viewer,
                focus: SmallVec::new(),
                canvas: CANVAS,
                nav: Nav::default(),
                visible: SmallVec::new(),
                media_playing: false,
            },
        }
    }

    /// A listed folder with the pictures `0.jpg` to `19.jpg` and room for all of them.
    fn folder() -> Self {
        let mut sim = Self::empty(1000 * PICTURE);
        sim.open_folder(Files::of(0, &names(20)));
        sim
    }

    fn open_folder(&mut self, files: Files) {
        let at = files.files[0].0.clone();
        let view = FolderView::default();
        self.step([Input::Command(
            OpId(1),
            Command::OpenFolder {
                at,
                view,
                first: None,
            },
        )]);
        let (run, ..) = self.lists.pop().unwrap();
        let snapshot = files.snapshot(run.set, 2, ListState::Complete);
        self.step([Input::Listed(run, snapshot), Input::ListEnded(run, Ok(()))]);
        self.set = run.set;
        assert!(matches!(
            self.events[..],
            [Event::SetOpened { focus: None, .. }]
        ));
        self.events.clear();
    }

    fn gpu(&mut self, textures: u64) -> HeadlessUploader {
        let gpu = HeadlessUploader::new(16384, textures * TEXTURE);
        self.step([Input::Gpu(Arc::new(gpu.clone()))]);
        gpu
    }

    fn item(&self, slot: u32) -> ItemId {
        ItemId {
            set: self.set,
            slot,
        }
    }

    fn focus(&mut self, slot: u32) {
        let need = FocusNeed::Fit;
        let item = self.item(slot);
        self.demand.focus = smallvec![FocusItem {
            item,
            page: 0,
            need
        }];
        self.send_demand();
    }

    fn send_demand(&mut self) {
        self.demand.rev += 1;
        let demand = Box::new(self.demand.clone());
        self.step([Input::Demand(ViewId(1), demand)]);
    }

    fn step(&mut self, inputs: impl IntoIterator<Item = Input>) {
        let out = self.core.step(self.now, inputs);
        out.changes.deliver(&mut self.front, &mut self.events);
        for slot in out.abandoned {
            self.running.retain(|(_, s, _)| *s != slot);
            self.abandoned.push(slot);
        }
        self.lists.extend(out.lists);
        self.arrange.extend(out.arrange);
        for (slot, job) in out.jobs {
            assert!(slot <= 2, "there are only two general threads");
            assert!(
                self.running.iter().all(|(_, s, _)| *s != slot),
                "slot {slot} is taken"
            );
            let (what, cost) = match (&job.work, job.stage) {
                (Work::Upload(..), _) => ("upload", 1),
                (_, Stage::Preview) => ("preview", 5),
                (_, Stage::Fit(_)) => ("fit", 40),
                (_, Stage::Full) => ("full", 200),
            };
            let name = name_of(&job.location);
            self.log.push(format!("{what} {name}"));
            let end = match self.fates.get(&name) {
                Some(Fate::Hangs) => Duration::MAX,
                _ => self.now + ms(cost),
            };
            self.running.push((end, slot, job));
        }
    }

    /// Lets the simulated time pass.
    fn run(&mut self, time: Duration) {
        let end = self.now + time;
        loop {
            let ends = |(end, _, job): &(Duration, usize, Job)| match job.cancel.is_cancelled() {
                // A decoder looks at its token once per band.
                true if *end != Duration::MAX => (*end).min(self.now),
                _ => *end,
            };
            let first = (0..self.running.len()).min_by_key(|i| ends(&self.running[*i]));
            let job_ends = first.map_or(Duration::MAX, |i| ends(&self.running[i]));
            let timer = self.core.timer().unwrap_or(Duration::MAX);
            let next = job_ends.min(timer);
            if next > end {
                break;
            }
            assert!(next >= self.now, "a timer in the past would never end");
            self.now = next;
            match first {
                Some(index) if job_ends == next => {
                    let (_, _, job) = self.running.swap_remove(index);
                    self.finish(job);
                }
                _ => self.step([]),
            }
        }
        self.now = end;
    }

    /// Runs until nothing is left to do, for a minute at most.
    fn settle(&mut self) {
        self.run(ms(60_000));
        assert_eq!(self.core.timer(), None, "a timer is left at rest");
        assert!(self.running.is_empty());
        assert!(self.core.jobs.is_empty());
    }

    fn finish(&mut self, job: Job) {
        let id = job.id;
        let name = name_of(&job.location);
        let fate = self.fates.get(&name).copied().unwrap_or(Fate::Fine);
        let outcome = match job.work {
            _ if job.cancel.is_cancelled() => Outcome::Failed(DecodeError::Cancelled),
            Work::Upload(key, _) => Outcome::Uploaded(key, upload(&job.gpu, key, job.class)),
            Work::Decode(_) => {
                let mtime_ns = Some(self.versions.get(&name).copied().unwrap_or_default());
                let version = Version {
                    size: Some(1000),
                    mtime_ns,
                    etag: None,
                };
                let source = SourceKey::new(b"", &job.location, &version);
                let header = Header {
                    key: source,
                    version,
                    full_size: Size::new(6000, 4000),
                    format: FormatId::Jpeg,
                    is_animated: false,
                    pages: 1,
                    memory: None,
                };
                self.step([Input::Opened(id, Box::new(header))]);
                match (fate, job.stage) {
                    (Fate::Fails, _) => Outcome::Failed(VfsError::from(VfsErrorKind::Busy).into()),
                    (Fate::NoPreview, Stage::Preview) => Outcome::NoPreview,
                    (_, stage) => {
                        let picture = picture(stage);
                        let stage = match picture.quality {
                            Quality::Full => SurfaceStage::Full,
                            Quality::Fit => SurfaceStage::Fit(CANVAS),
                            _ => SurfaceStage::Preview,
                        };
                        let key = SurfaceKey {
                            source,
                            page: job.page,
                            stage,
                        };
                        let cut_off = fate == Fate::CutOff && stage != SurfaceStage::Preview;
                        Outcome::Made(Made {
                            key,
                            picture: Arc::new(picture),
                            bytes: PICTURE,
                            upload: upload(&job.gpu, key, job.class),
                            damage: cut_off.then(|| DecodeError::damaged("cut off")),
                        })
                    }
                }
            }
        };
        self.step([Input::Done(Box::new(Done {
            job: id,
            session: None,
            outcome,
        }))]);
    }

    /// The jobs since the last call.
    fn started(&mut self) -> Vec<String> {
        std::mem::take(&mut self.log)
    }

    fn quality(&self, slot: u32) -> Option<Quality> {
        self.front.view(self.item(slot)).quality
    }

    /// Moves by one picture every `pause` with the key held.
    fn hold(&mut self, slots: std::ops::RangeInclusive<u32>, pause: Duration) {
        self.demand.nav = Nav {
            direction: Direction::Forward,
            items_per_second: 1.0 / pause.as_secs_f32(),
            held: true,
        };
        for slot in slots {
            self.focus(slot);
            self.run(pause);
        }
    }
}

fn names(count: u32) -> Vec<String> {
    (0..count).map(|n| format!("{n}.jpg")).collect()
}

fn name_of(location: &Location) -> String {
    let path = location.path.to_string_lossy().replace('\\', "/");
    let name = path.rsplit('/').next().unwrap();
    name.trim_end_matches(".jpg").to_owned()
}

fn picture(stage: Stage) -> Decoded {
    let size = Size::new(2, 2);
    Decoded {
        base: Arc::new(PixelBuf::new(PixelFormat::Rgba8, size, Alpha::Opaque).unwrap()),
        gain_map: None,
        second_eye: None,
        orientation: Orientation::Normal,
        full_size: Size::new(6000, 4000),
        quality: match stage {
            Stage::Preview => Quality::Preview,
            Stage::Fit(_) => Quality::Fit,
            Stage::Full => Quality::Full,
        },
    }
}

fn write(gpu: &dyn Uploader, desc: &TextureDesc) -> Result<(), UploadError> {
    let mut lease = gpu.begin(desc)?;
    lease.write(0, &[0; 16], &Cancel::new())?;
    lease.finish()
}

fn upload(gpu: &Option<Gpu>, key: SurfaceKey, class: TextureClass) -> Upload {
    let Some(gpu) = gpu else {
        return Upload::NoGpu;
    };
    let desc = TextureDesc {
        key,
        size: Size::new(2, 2),
        format: UploadFormat::Rgba8Srgb,
        alpha: TextureAlpha::Opaque,
        to_working: [[0.0; 3]; 3],
        mips: false,
        class,
    };
    match write(&*gpu.uploader, &desc) {
        Ok(()) => Upload::Done(gpu.generation),
        Err(error) => Upload::Refused(error),
    }
}

/// Fits and full pictures, the work that a held key must not start.
fn slow(log: &[String]) -> Vec<&String> {
    let slow = |job: &&String| job.starts_with("fit") || job.starts_with("full");
    log.iter().filter(slow).collect()
}

#[test]
fn an_opened_file_is_decoded_before_a_window_asks() {
    let mut sim = Sim::empty(1000);
    let files = vec!["folder/7.jpg".into()];
    let open = Command::OpenFiles { files, focus: 0 };
    let out = sim
        .core
        .step(sim.now, [Input::Command(OpId(3), open.clone())]);
    assert_eq!((out.jobs.len(), out.lists.len()), (1, 1));
    assert_eq!(out.jobs[0].0, 0, "the focus thread is free");

    let mut sim = Sim::empty(1000);
    sim.step([Input::Command(OpId(3), open)]);
    let Event::SetOpened {
        op: OpId(3),
        set,
        focus: Some(focus),
    } = sim.events[0]
    else {
        panic!("{:?}", sim.events);
    };
    assert_eq!((focus.set, focus.slot), (set, 0));
    assert!(sim.front.snapshot(set).is_some());
    sim.set = set;
    sim.run(ms(100));
    assert_eq!(sim.started(), ["preview 7", "fit 7"]);

    // The first demand of the window finds the picture ready.
    sim.focus(0);
    sim.run(ms(100));
    assert_eq!(sim.started(), [""; 0]);
    assert_eq!(sim.core.views.len(), 1);
}

#[test]
fn at_rest_the_neighbours_follow_and_then_the_full_picture() {
    let mut sim = Sim::folder();
    let gpu = sim.gpu(100);
    sim.focus(5);
    sim.run(ms(249));
    let first = [
        "preview 5",
        "fit 6",
        "fit 7",
        "fit 5",
        "fit 8",
        "fit 4",
        "fit 3",
    ];
    assert_eq!(sim.started(), first);
    assert_eq!(sim.quality(5), Some(Quality::Fit));
    sim.settle();
    assert_eq!(sim.started(), ["full 5"]);
    assert_eq!(sim.quality(5), Some(Quality::Full));
    let class = |sim: &Sim, slot| {
        let surface = sim.front.view(sim.item(slot)).surface.unwrap();
        gpu.texture(&surface).unwrap().desc.class
    };
    assert_eq!(class(&sim, 5), TextureClass::Pinned);
    assert_eq!(class(&sim, 6), TextureClass::Neighbour);

    // The full picture goes with the focus, and only the new neighbour is missing.
    let full = sim.front.view(sim.item(5)).surface.unwrap();
    sim.focus(6);
    sim.run(ms(200));
    assert_eq!(sim.started(), ["fit 9"]);
    assert_eq!(gpu.texture(&full).unwrap().desc.class, TextureClass::Idle);
    assert_eq!(class(&sim, 6), TextureClass::Pinned);
}

#[test]
fn a_held_key_starts_no_fit_and_no_full_decode() {
    let mut sim = Sim::folder();
    sim.gpu(100);
    sim.focus(0);
    sim.settle();
    sim.started();

    // Slower than the settling time too: some keyboards repeat ten times a second.
    sim.hold(1..=6, ms(33));
    sim.hold(7..=9, ms(400));
    let log = sim.started();
    assert_eq!(slow(&log), [""; 0]);
    assert_eq!(sim.quality(9), Some(Quality::Preview));
    assert!(log.contains(&"preview 17".to_owned()), "{log:?}");

    // The key comes up. The last picture is the first one to become sharp.
    sim.demand.nav.held = false;
    sim.demand.nav.items_per_second = 0.0;
    sim.send_demand();
    assert_eq!(sim.started()[0], "fit 9");
}

#[test]
fn a_fast_run_settles_by_itself() {
    let mut sim = Sim::folder();
    sim.demand.nav.items_per_second = 12.0;
    sim.focus(3);
    sim.run(ms(79));
    assert_eq!(slow(&sim.started()), [""; 0]);
    sim.run(ms(1));
    assert_eq!(sim.started()[0], "fit 3");
}

#[test]
fn a_held_key_stops_the_decodes_that_run() {
    let mut sim = Sim::folder();
    sim.focus(3);
    sim.run(ms(10));
    assert_eq!(sim.started(), ["preview 3", "fit 4", "fit 5", "fit 3"]);
    sim.hold(4..=4, ms(1));
    let running: Vec<Stage> = sim.running.iter().map(|(_, _, job)| job.stage).collect();
    assert!(running.iter().all(|stage| *stage == Stage::Preview));
    assert_eq!(slow(&sim.started()), [""; 0]);
}

#[test]
fn a_new_focus_keeps_the_work_that_still_counts() {
    let mut sim = Sim::folder();
    sim.focus(5);
    sim.run(ms(10));
    assert_eq!(sim.started(), ["preview 5", "fit 6", "fit 7", "fit 5"]);
    // 6 becomes the focus while it is being decoded, and 5 is now a neighbour.
    sim.focus(6);
    assert!(
        sim.running
            .iter()
            .all(|(_, _, job)| !job.cancel.is_cancelled())
    );
    sim.run(ms(150));
    assert_eq!(sim.started(), ["fit 8", "fit 9", "fit 4"]);

    sim.focus(15);
    sim.run(ms(1));
    sim.started();
    sim.focus(1);
    assert!(
        sim.running
            .iter()
            .all(|(_, _, job)| job.cancel.is_cancelled())
    );
    sim.run(ms(1));
    assert_eq!(sim.started(), ["preview 1", "fit 2", "fit 3"]);
}

#[test]
fn a_change_of_direction_turns_the_list_around() {
    let mut sim = Sim::folder();
    sim.demand.nav.direction = Direction::Backward;
    sim.focus(1);
    sim.run(ms(200));
    // The far end counts as a neighbour.
    let log = [
        "preview 1",
        "fit 0",
        "fit 19",
        "fit 1",
        "fit 18",
        "fit 2",
        "fit 3",
    ];
    assert_eq!(sim.started(), log);
}

#[test]
fn views_on_the_same_file_share_one_decode() {
    let mut sim = Sim::folder();
    sim.focus(5);
    let first = sim.set;
    sim.events.clear();
    sim.open_folder(Files::of(0, &names(20)));
    assert_ne!(sim.set, first);
    let mut other = sim.demand.clone();
    other.focus[0].item = sim.item(5);
    other.canvas = Size::new(3000, 2000);
    sim.step([Input::Demand(ViewId(2), Box::new(other))]);
    sim.run(ms(200));
    let log = sim.started();
    assert_eq!(log.iter().filter(|job| *job == "fit 5").count(), 1);
    assert_eq!(log.iter().filter(|job| *job == "preview 5").count(), 1);
    let pixels = |set| sim.front.view(ItemId { set, slot: 5 }).pixels;
    assert!(pixels(first).is_some() && pixels(sim.set).is_some());

    // One window closes, and the other keeps its pictures.
    sim.step([Input::CloseView(ViewId(1))]);
    sim.step([Input::Command(OpId(9), Command::CloseSet(first))]);
    assert!(sim.front.snapshot(first).is_none());
    sim.settle();
    let log = sim.started();
    assert_eq!(slow(&log), ["full 5"]);
}

#[test]
fn a_larger_canvas_needs_a_new_decode_and_a_smaller_one_does_not() {
    let mut sim = Sim::folder();
    sim.demand.media_playing = true;
    sim.focus(5);
    sim.run(ms(100));
    assert_eq!(
        sim.started(),
        ["preview 5", "fit 5"],
        "no neighbours beside a film"
    );
    sim.demand.canvas = Size::new(700, 500);
    sim.send_demand();
    sim.run(ms(100));
    assert_eq!(sim.started(), [""; 0]);
    sim.demand.canvas = Size::new(2500, 1400);
    sim.send_demand();
    sim.run(ms(100));
    assert_eq!(sim.started(), ["fit 5"]);
}

#[test]
fn a_zoom_asks_for_the_full_picture_at_once() {
    let mut sim = Sim::folder();
    sim.focus(5);
    sim.run(ms(100));
    sim.started();
    sim.demand.focus[0].need = FocusNeed::Full;
    sim.send_demand();
    assert_eq!(sim.started(), ["full 5"]);
}

#[test]
fn small_machines_wait_for_a_request_of_the_full_picture() {
    let mut sim = Sim::folder();
    let memory = Memory {
        total: 4 << 30,
        available: 3 << 30,
    };
    sim.step([Input::Memory(memory)]);
    sim.focus(5);
    sim.settle();
    assert!(!sim.started().contains(&"full 5".to_owned()));
}

#[test]
fn a_run_past_files_without_a_preview_waits() {
    let mut sim = Sim::folder();
    sim.fates = (0..20).map(|n| (n.to_string(), Fate::NoPreview)).collect();
    sim.hold(3..=5, ms(33));
    sim.run(ms(1000));
    let mut log = sim.started();
    assert_eq!(slow(&log), [""; 0]);
    let count = log.len();
    log.sort();
    log.dedup();
    assert_eq!(log.len(), count, "each file is asked once");
}

#[test]
fn a_thread_that_hangs_gets_a_successor_twice() {
    let mut sim = Sim::folder();
    sim.demand.media_playing = true;
    for slot in [2, 4, 6] {
        sim.fates.insert(slot.to_string(), Fate::Hangs);
        sim.focus(slot);
        sim.focus(slot + 1);
        // The next picture does not wait for the thread.
        sim.run(ms(100));
        assert!(sim.front.view(sim.item(slot + 1)).pixels.is_some());
        sim.run(ms(5000));
    }
    assert_eq!(sim.abandoned, [0, 0]);
    assert_eq!(sim.core.timer(), None);
}

#[test]
fn a_damaged_file_shows_what_is_there_and_why_it_ends() {
    let mut sim = Sim::folder();
    sim.gpu(100);
    sim.fates.insert("5".into(), Fate::CutOff);
    sim.focus(5);
    sim.settle();
    let view = sim.front.view(sim.item(5));
    assert_eq!(view.quality, Some(Quality::Full));
    let error = view.error.unwrap();
    assert!(matches!(
        &*error,
        DecodeError::Damaged { partial: None, .. }
    ));
    let failed = |event: &&Event| matches!(event, Event::ItemFailed { .. });
    assert_eq!(sim.events.iter().filter(failed).count(), 1);
}

#[test]
fn a_failure_ends_the_work_until_the_item_comes_back() {
    let mut sim = Sim::folder();
    sim.fates.insert("5".into(), Fate::Fails);
    sim.focus(5);
    sim.settle();
    assert!(sim.front.view(sim.item(5)).error.is_some());
    let tries = |log: Vec<String>| log.iter().filter(|job| job.ends_with(" 5")).count();
    assert_eq!(tries(sim.started()), 1);
    sim.fates.clear();
    sim.focus(12);
    sim.settle();
    sim.focus(5);
    sim.settle();
    let view = sim.front.view(sim.item(5));
    assert!(view.error.is_none() && view.pixels.is_some());
}

#[test]
fn a_video_is_refused_without_reading_it() {
    let mut sim = Sim::empty(1000);
    let names = ["0.jpg", "clip.mp4", "2.jpg"].map(String::from);
    sim.open_folder(Files::of(0, &names));
    sim.focus(1);
    sim.settle();
    let mut log = sim.started();
    log.sort();
    assert_eq!(log, ["fit 0", "fit 2"]);
    let error = sim.front.view(sim.item(1)).error.unwrap();
    assert!(matches!(
        *error,
        DecodeError::Unsupported {
            format: FormatId::Mp4,
            ..
        }
    ));
}

#[test]
fn pictures_from_before_the_device_are_only_uploaded() {
    let mut sim = Sim::folder();
    sim.focus(5);
    sim.settle();
    assert_eq!(sim.quality(5), None);
    assert!(sim.front.view(sim.item(5)).pixels.is_some());
    sim.started();
    let gpu = sim.gpu(100);
    sim.settle();
    let log = sim.started();
    assert_eq!(log[0], "upload 5");
    assert_eq!((log.len(), slow(&log).len()), (6, 0));
    assert_eq!(sim.quality(5), Some(Quality::Full));

    // The device is lost and a new one takes its place.
    sim.step([Input::GpuLost]);
    assert_eq!(sim.quality(5), None);
    gpu.lose();
    sim.gpu(100);
    sim.settle();
    assert_eq!(slow(&sim.started()), [""; 0]);
    assert_eq!(sim.quality(5), Some(Quality::Full));
}

#[test]
fn a_texture_that_was_dropped_comes_back_from_memory() {
    let mut sim = Sim::folder();
    let gpu = sim.gpu(100);
    sim.focus(5);
    sim.settle();
    sim.started();
    let surface = sim.front.view(sim.item(5)).surface.unwrap();
    gpu.drop_texture(&surface);
    sim.step([Input::Evicted(vec![surface])]);
    assert_eq!(sim.quality(5), Some(Quality::Fit));
    sim.settle();
    assert_eq!(sim.started(), ["upload 5"]);
    assert_eq!(sim.quality(5), Some(Quality::Full));
}

#[test]
fn a_cancelled_upload_can_take_a_texture_along() {
    let mut sim = Sim::folder();
    let gpu = sim.gpu(100);
    sim.focus(5);
    sim.run(ms(100));
    sim.started();
    sim.demand.focus[0].need = FocusNeed::Full;
    sim.send_demand();
    // The renderer sends no news about uploads that did not end.
    let surface = sim.front.view(sim.item(5)).surface.unwrap();
    gpu.drop_texture(&surface);
    sim.demand.focus[0].need = FocusNeed::Fit;
    sim.send_demand();
    sim.run(ms(1));
    assert_eq!(sim.started(), ["full 5", "upload 5"]);
}

#[test]
fn neighbours_do_not_fight_for_a_small_budget() {
    let mut sim = Sim::empty(3 * PICTURE);
    sim.open_folder(Files::of(0, &names(20)));
    let gpu = sim.gpu(2);
    for slot in 5..8 {
        sim.focus(slot);
        // The hook of the renderer, one step late.
        for _ in 0..200 {
            let gone: Vec<SurfaceKey> = gpu.started();
            let gone = gone.into_iter().filter(|key| !gpu.resident(key));
            sim.step([Input::Evicted(gone.collect())]);
            sim.run(ms(20));
        }
        sim.settle();
        assert!(sim.quality(slot) >= Some(Quality::Fit));
        assert!(sim.started().len() < 40);
    }
    assert!(sim.core.cache.used() <= 3 * PICTURE);
}

#[test]
fn a_changed_file_is_decoded_again() {
    let mut sim = Sim::folder();
    sim.focus(5);
    sim.settle();
    sim.started();
    sim.versions.insert("5".into(), 77);
    let set = sim.set;
    sim.step([Input::Command(OpId(2), Command::Refresh { set })]);
    let (run, request, _) = sim.lists.pop().unwrap();
    assert_eq!(request.known.unwrap().rev, 2);
    let mut files = Files::of(0, &names(21));
    files.changed.insert(5, 77);
    let snapshot = files.snapshot(set, 3, ListState::Complete);
    sim.step([Input::Listed(run, snapshot)]);
    assert!(matches!(
        sim.events.last(),
        Some(Event::SetChanged {
            rev: 3,
            change: SetChange::Appended,
            ..
        })
    ));
    sim.settle();
    assert_eq!(sim.started(), ["preview 5", "fit 5", "full 5"]);
}

#[test]
fn pictures_are_decoded_again_for_a_setting() {
    let mut sim = Sim::folder();
    sim.focus(5);
    sim.settle();
    sim.started();
    sim.step([Input::DecodeAgain]);
    sim.settle();
    let started = sim.started();
    for job in ["preview 5", "fit 5", "full 5"] {
        assert!(started.iter().any(|name| name == job), "{started:?}");
    }
}

#[test]
fn a_new_order_waits_for_the_one_before() {
    let mut sim = Sim::folder();
    let set = sim.set;
    let filter = |query: &str| {
        let query = query.to_owned();
        Input::Command(OpId(2), Command::SetFilter { set, query })
    };
    sim.step([filter("a")]);
    sim.step([filter("ab")]);
    sim.step([filter("abc")]);
    let (run, old, view) = sim.arrange.pop().unwrap();
    assert_eq!((sim.arrange.len(), &*view.filter), (0, "a"));
    let mut arranged = (*old).clone();
    arranged.rev += 1;
    arranged.order = Arc::from([3, 1]);
    sim.step([Input::Arranged(run, arranged)]);
    let (_, old, view) = sim.arrange.pop().unwrap();
    assert_eq!((old.order.len(), &*view.filter), (2, "abc"));

    // The lister that runs gets the new view, and what the old one says does not count.
    sim.step([Input::Command(OpId(3), Command::Refresh { set })]);
    sim.step([filter("")]);
    let (new, request, _) = sim.lists.pop().unwrap();
    let (old, _, cancel) = sim.lists.pop().unwrap();
    assert!(cancel.is_cancelled() && request.view.filter.is_empty());
    let snapshot = |count| Files::of(0, &names(count)).snapshot(set, 9, ListState::Complete);
    sim.step([Input::Listed(old, snapshot(1))]);
    assert_eq!(sim.core.sets[&set].snapshot.order.len(), 2);
    sim.step([Input::Listed(new, snapshot(4))]);
    assert_eq!(sim.core.sets[&set].snapshot.order.len(), 4);
}

#[test]
fn a_listing_that_was_stopped_keeps_what_it_has() {
    let mut sim = Sim::folder();
    let set = sim.set;
    let view = FolderView {
        subfolders: true,
        ..FolderView::default()
    };
    sim.step([Input::Command(OpId(2), Command::SetView { set, view })]);
    let (run, _, cancel) = sim.lists.pop().unwrap();
    let state = ListState::Listing { found: 30 };
    let snapshot = |rev| Files::of(0, &names(30)).snapshot(set, rev, state.clone());
    sim.step([Input::Listed(run, snapshot(9))]);
    sim.step([Input::Command(OpId(3), Command::StopListing { set })]);
    assert!(cancel.is_cancelled());
    sim.step([Input::ListEnded(run, Err(VfsErrorKind::Cancelled.into()))]);
    let stopped = &sim.core.sets[&set];
    assert_eq!(stopped.snapshot.order.len(), 30);
    assert!(stopped.view.subfolders && stopped.is_idle());
    assert!(matches!(stopped.snapshot.state, ListState::Partial(_)));
    assert!(sim.lists.is_empty(), "it does not begin again");
}

#[test]
fn a_folder_that_does_not_open_leaves_no_set() {
    let mut sim = Sim::empty(1000);
    let at = Files::of(0, &names(1)).files[0].0.clone();
    let view = FolderView::default();
    let open = Command::OpenFolder {
        at,
        view,
        first: None,
    };
    sim.step([Input::Command(OpId(4), open)]);
    assert!(sim.events.is_empty());
    let (run, ..) = sim.lists.pop().unwrap();
    let error = VfsError::from(VfsErrorKind::NotFound);
    sim.step([Input::ListEnded(run, Err(error))]);
    assert!(matches!(
        &sim.events[..],
        [Event::OpenFailed { op: OpId(4), error }] if error.kind == VfsErrorKind::NotFound
    ));
    assert!(sim.core.sets.is_empty());
}

#[test]
fn an_old_demand_does_not_replace_a_new_one() {
    let mut sim = Sim::folder();
    sim.focus(5);
    let mut old = sim.demand.clone();
    old.rev -= 1;
    old.focus[0].item = sim.item(12);
    sim.step([Input::Demand(ViewId(1), Box::new(old))]);
    assert_eq!(sim.core.views[0].demand.focus[0].item, sim.item(5));
}
