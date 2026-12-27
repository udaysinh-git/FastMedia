//! The engine with its threads and the real decoders. The tests wait for events and never for a
//! time. The limit in `wait` only ends a test that has failed.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use fm_core::{
    ByteSource, Cancel, DecodeError, ItemId, ListState, Location, Quality, SetId, SetSnapshot,
    Size, SurfaceStage, TextureAlpha, TextureDesc, UploadError, UploadFormat, Uploader, VfsError,
    VfsErrorKind,
};
use fm_testkit::corpus_bytes;
use fm_testkit::uploader::HeadlessUploader;
use fm_vfs::ListRequest;

use crate::fake::Files;
use crate::job::{Outside, Texture};
use crate::{Command, Engine, EngineConfig, Event, FolderView, SetChange};

/// Reads the corpus and lists the opened folder as `b.jpg` and `c.png`.
struct Corpus;

impl Outside for Corpus {
    fn known_files(&self, set: SetId, files: &[Location]) -> SetSnapshot {
        Files::new(files).snapshot(set, 1, ListState::Listing { found: 0 })
    }

    fn arrange(&self, snapshot: &SetSnapshot, _: &FolderView) -> SetSnapshot {
        SetSnapshot {
            rev: snapshot.rev + 1,
            order: snapshot.order.iter().rev().copied().collect(),
            rank: snapshot.rank.iter().rev().copied().collect(),
            ..snapshot.clone()
        }
    }

    fn list(
        &self,
        request: &ListRequest,
        _: &Cancel,
        publish: &mut dyn FnMut(SetSnapshot),
    ) -> Result<(), VfsError> {
        let known = request.known.as_ref().unwrap();
        let mut files: Vec<Location> = (0..known.rank.len() as u32)
            .filter_map(|slot| known.store.location(slot))
            .collect();
        if files.len() == 1 {
            files.push(location("c.png"));
        }
        let listed = Files::new(&files);
        let listed = listed.snapshot(request.set, known.rev + 1, ListState::Complete);
        // The engine lists again when the order changes before the end of a run.
        let reversed = request.view.sort.descending;
        publish(if reversed {
            self.arrange(&listed, &request.view)
        } else {
            listed
        });
        Ok(())
    }

    fn open(
        &self,
        location: &Location,
        _: u64,
        _: &Cancel,
    ) -> Result<Arc<dyn ByteSource>, VfsError> {
        let path = location.path.to_string_lossy();
        if path.contains("missing") {
            return Err(VfsErrorKind::NotFound.into());
        }
        let name = path.rsplit(['/', '\\']).next().unwrap();
        Ok(Arc::new(fm_core::MemorySource::new(corpus_bytes(name))))
    }

    /// Without the colours, which belong to `fm-decode`.
    fn upload(
        &self,
        to: &dyn Uploader,
        texture: Texture<'_>,
        cancel: &Cancel,
    ) -> Result<(), UploadError> {
        let size = texture.pixels.size();
        let mut lease = to.begin(&TextureDesc {
            key: texture.key,
            size,
            format: UploadFormat::Rgba8Srgb,
            alpha: TextureAlpha::Opaque,
            to_working: [[0.0; 3]; 3],
            mips: texture.mips,
            class: texture.class,
        })?;
        for y in 0..size.height {
            lease.write(y, texture.pixels.row(y), cancel)?;
        }
        lease.finish()
    }
}

fn location(name: &str) -> Location {
    Location {
        place: fm_core::PlaceId::LOCAL,
        path: fm_core::VPath::local(format!("corpus/{name}")),
        member: None,
    }
}

struct Desk {
    engine: Engine,
    woken: Receiver<()>,
    wakes: Arc<AtomicUsize>,
    events: Vec<Event>,
}

impl Desk {
    fn new() -> Self {
        let (wake, woken) = channel();
        let wakes = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&wakes);
        let config = EngineConfig {
            canvas: Size::new(120, 160),
            cache_bytes: Some(64 << 20),
        };
        let wake = Arc::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
            // The test may have ended.
            let _ = wake.send(());
        });
        Self {
            engine: Engine::start_with(config, wake, Arc::new(Corpus)),
            woken,
            wakes,
            events: Vec::new(),
        }
    }

    fn wait(&mut self, until: impl Fn(&Engine, &[Event]) -> bool) {
        while !until(&self.engine, &self.events) {
            let woken = self.woken.recv_timeout(Duration::from_secs(60));
            woken.expect("the engine says no more");
            self.engine.drain(&mut self.events);
        }
    }

    fn open(&mut self, name: &str) -> ItemId {
        let files = vec![PathBuf::from("corpus").join(name)];
        let op = self.engine.send(Command::OpenFiles { files, focus: 0 });
        let opened = |events: &[Event]| {
            events.iter().find_map(|event| match event {
                Event::SetOpened {
                    op: answer, focus, ..
                } if *answer == op => *focus,
                _ => None,
            })
        };
        self.wait(|_, events| opened(events).is_some());
        opened(&self.events).unwrap()
    }
}

#[test]
fn a_file_goes_from_the_disk_to_the_gpu() {
    let mut desk = Desk::new();
    let gpu = HeadlessUploader::new(4096, 1 << 30);
    desk.engine.gpu_ready(Arc::new(gpu.clone()));
    let item = desk.open("b.jpg");
    desk.wait(|engine, _| engine.view(item).quality >= Some(Quality::Fit));

    let view = desk.engine.view(item);
    assert_eq!(view.full_size, Some(Size::new(480, 640)), "turned by EXIF");
    assert_eq!(view.format, Some(fm_core::FormatId::Jpeg));
    assert!(view.error.is_none());
    let pixels = view.pixels.unwrap();
    let texture = gpu.texture(&view.surface.unwrap()).unwrap();
    assert_eq!(texture.desc.size, pixels.base.size());
    assert_eq!(&*texture.rows, pixels.base.bytes());

    // The listing has come in, and the neighbour is on its way to the GPU too.
    desk.wait(|_, events| {
        let appended = |event: &Event| {
            matches!(
                event,
                Event::SetChanged {
                    change: SetChange::Appended,
                    ..
                }
            )
        };
        events.iter().any(appended)
    });
    let png = ItemId { slot: 1, ..item };
    desk.wait(|engine, _| engine.view(png).surface.is_some());
    let stage = desk.engine.view(png).surface.unwrap().stage;
    assert_eq!(stage, SurfaceStage::Full, "PNG has no smaller sizes");
}

#[test]
fn one_wake_until_the_interface_comes() {
    let mut desk = Desk::new();
    let missing = desk.open("missing.jpg");
    desk.wait(|engine, _| engine.view(missing).error.is_some());
    let error = desk.engine.view(missing).error.unwrap();
    assert!(matches!(
        &*error,
        DecodeError::Source(VfsError {
            kind: VfsErrorKind::NotFound,
            ..
        })
    ));

    // Nothing is drained while these run to their end. An event of the first file may wait too.
    let before = desk.wakes.load(Ordering::SeqCst);
    for _ in 0..5 {
        let files = vec![PathBuf::from("corpus/a.jpg")];
        desk.engine.send(Command::OpenFiles { files, focus: 0 });
    }
    desk.engine.shutdown(Duration::from_secs(60));
    let wakes = desk.wakes.load(Ordering::SeqCst) - before;
    assert!(wakes <= 1, "{wakes}");
}

#[test]
fn a_new_order_arrives_as_a_snapshot() {
    let mut desk = Desk::new();
    let item = desk.open("a.jpg");
    let set = item.set;
    let order = |engine: &Engine| engine.snapshot(set).map(|set| set.order.to_vec());
    desk.wait(|engine, _| order(engine) == Some(vec![0, 1]));
    let sort = fm_core::Sort {
        descending: true,
        ..Default::default()
    };
    desk.engine.send(Command::SetSort { set, sort });
    desk.wait(|engine, _| order(engine) == Some(vec![1, 0]));
    desk.engine.send(Command::CloseSet(set));
    // Closing gives no event, so another answer has to bring it.
    desk.open("missing.jpg");
    assert!(desk.engine.snapshot(set).is_none());
}

#[test]
fn the_threads_end_with_the_last_engine() {
    let mut desk = Desk::new();
    desk.open("a.jpg");
    let other = desk.engine.clone();
    drop(desk);
    // Still at work for the other clone.
    other.shutdown(Duration::from_secs(60));
    other.shutdown(Duration::ZERO);
}
