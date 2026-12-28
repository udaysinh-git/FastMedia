//! The upload path from decode threads to complete textures.

// The setting in clippy.toml covers only the test functions themselves.
#![allow(clippy::unwrap_used)]

use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use fm_core::{
    Cancel, Size, SourceKey, SurfaceKey, SurfaceStage, TextureAlpha, TextureClass, TextureDesc,
    UploadError, UploadFormat, Uploader,
};
use fm_gpu::{GpuContext, PoolHooks, SRGB_TO_REC2020, TexturePool, wgpu};
use fm_gpu_test::{headless, read_back};

const MIB: u64 = 1 << 20;

struct Setup {
    gpu: GpuContext,
    pool: Arc<TexturePool>,
    wakes: Receiver<()>,
    evicted: Arc<Mutex<Vec<SurfaceKey>>>,
}

fn setup(budget: u64) -> Option<Setup> {
    let gpu = headless()?;
    let (wake, wakes) = channel();
    let evicted = Arc::new(Mutex::new(Vec::new()));
    let gone = evicted.clone();
    let hooks = PoolHooks {
        // Fails when the test has already ended.
        wake: Arc::new(move || {
            let _ = wake.send(());
        }),
        evicted: Arc::new(move |keys| gone.lock().unwrap().extend_from_slice(keys)),
    };
    let pool = TexturePool::with_budget(&gpu, hooks, budget);
    Some(Setup {
        gpu,
        pool,
        wakes,
        evicted,
    })
}

impl Setup {
    /// One frame of the interface thread.
    fn frame(&self, max_bytes: u64) -> bool {
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        let more = self.pool.record(&self.gpu, &mut encoder, max_bytes);
        self.gpu.queue.submit([encoder.finish()]);
        self.pool.submitted(&self.gpu);
        more
    }

    fn add(&self, id: u8, size: Size, class: TextureClass) -> Result<(), UploadError> {
        let desc = TextureDesc {
            class,
            ..desc(id, size)
        };
        let mut lease = self.pool.begin(&desc)?;
        let bytes = vec![id; desc.format.row_bytes(size.width) as usize * size.height as usize];
        lease.write(0, &bytes, &Cancel::new())?;
        lease.finish()?;
        self.frame(u64::MAX);
        Ok(())
    }
}

fn key(id: u8) -> SurfaceKey {
    SurfaceKey {
        source: SourceKey([id; 16]),
        page: 0,
        stage: SurfaceStage::Full,
    }
}

fn desc(id: u8, size: Size) -> TextureDesc {
    TextureDesc {
        key: key(id),
        size,
        format: UploadFormat::Rgba8Srgb,
        alpha: TextureAlpha::Opaque,
        to_working: SRGB_TO_REC2020,
        mips: false,
        class: TextureClass::Neighbour,
    }
}

/// No two pixels of a row and no two rows are equal, so a shifted band is noticed.
fn pattern(size: Size) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(size.pixels() as usize * 4);
    for y in 0..size.height {
        for x in 0..size.width {
            let high = (x >> 8 | (y >> 8) << 4) as u8;
            bytes.extend_from_slice(&[x as u8, y as u8, high, (x * 7 + y * 13) as u8]);
        }
    }
    bytes
}

/// Uploads `size` from its own thread in bands of `band` rows, with frames in between.
fn arrives(size: Size, band: usize, mips: bool, max_bytes: u64) {
    let Some(setup) = setup(512 * MIB) else {
        return;
    };
    let sent = pattern(size);
    let mut frames = 0;
    thread::scope(|scope| {
        let decoder = scope.spawn(|| {
            let desc = TextureDesc {
                mips,
                ..desc(1, size)
            };
            let mut lease = setup.pool.begin(&desc).unwrap();
            assert!(setup.pool.resident(&key(1)));
            let row = desc.format.row_bytes(size.width) as usize;
            for (index, rows) in sent.chunks(row * band).enumerate() {
                let first = (index * band) as u32;
                lease.write(first, rows, &Cancel::new()).unwrap();
            }
            lease.finish().unwrap();
        });
        while setup.pool.texture(&key(1)).is_none() {
            if setup.wakes.recv_timeout(Duration::from_secs(20)).is_err() {
                assert!(decoder.is_finished(), "the decoder waits for ever");
                break;
            }
            while setup.frame(max_bytes) {
                frames += 1;
            }
            frames += 1;
        }
        decoder.join().unwrap();
    });
    let texture = setup
        .pool
        .texture(&key(1))
        .expect("the texture is complete");
    assert_eq!(texture.size, [size.width, size.height]);
    let texture = texture.view.texture();
    assert_eq!(texture.mip_level_count() > 1, mips);
    let arrived = read_back(&setup.gpu, texture);
    let wrong = arrived.bytes().iter().zip(&sent).position(|(a, b)| a != b);
    assert_eq!(wrong, None, "first wrong byte after {frames} frames");
    assert_eq!(arrived.bytes().len(), sent.len());
}

/// The check of task A3.
#[test]
fn a_pattern_of_24_megapixels_arrives_intact() {
    arrives(Size::new(6000, 4000), 137, false, 32 * MIB);
}

#[test]
fn mips_and_padded_rows_leave_the_picture_alone() {
    arrives(Size::new(333, 1001), 64, true, u64::MAX);
    arrives(Size::new(1, 3), 1, true, u64::MAX);
}

#[test]
fn a_frame_copies_no_more_than_it_may() {
    let Some(setup) = setup(512 * MIB) else {
        return;
    };
    let size = Size::new(2048, 1024);
    for id in 0..3 {
        let mut lease = setup.pool.begin(&desc(id, size)).unwrap();
        let bytes = vec![id; size.pixels() as usize * 4];
        lease.write(0, &bytes, &Cancel::new()).unwrap();
        lease.finish().unwrap();
    }
    // The one on screen goes first.
    setup.pool.reclassify(&key(2), TextureClass::Pinned);
    let ready = || [0, 1, 2].map(|id| setup.pool.texture(&key(id)).is_some());
    assert!(setup.frame(8 * MIB));
    assert_eq!(ready(), [false, false, true]);
    assert!(!setup.frame(16 * MIB));
    assert_eq!(ready(), [true; 3]);
}

#[test]
fn a_full_staging_pool_waits_and_can_be_cancelled() {
    let Some(setup) = setup(512 * MIB) else {
        return;
    };
    // 9 buffers are needed, and no frame gives one back.
    let size = Size::new(2048, 9 * 1024);
    let cancel = Cancel::new();
    thread::scope(|scope| {
        let decoder = scope.spawn(|| {
            let mut lease = setup.pool.begin(&desc(1, size)).unwrap();
            let bytes = vec![0; size.pixels() as usize * 4];
            lease.write(0, &bytes, &cancel)
        });
        for _ in 0..7 {
            setup.wakes.recv_timeout(Duration::from_secs(20)).unwrap();
        }
        thread::sleep(Duration::from_millis(50));
        assert!(!decoder.is_finished());
        cancel.cancel();
        assert_eq!(decoder.join().unwrap(), Err(UploadError::Cancelled));
    });
    assert!(!setup.pool.resident(&key(1)));

    // The buffers came back and stay for two seconds.
    let now = Instant::now();
    setup
        .gpu
        .device
        .poll(wgpu::PollType::wait_indefinitely())
        .unwrap();
    assert!(setup.pool.idle(now).is_some_and(|again| again > now));
    assert_eq!(setup.pool.idle(now + Duration::from_secs(10)), None);
    setup
        .add(2, Size::new(5, 5), TextureClass::Neighbour)
        .unwrap();
    assert!(setup.pool.texture(&key(2)).is_some());
}

#[test]
fn unfinished_and_impossible_uploads_leave_nothing_behind() {
    let Some(setup) = setup(512 * MIB) else {
        return;
    };
    let size = Size::new(10, 10);
    let mut lease = setup.pool.begin(&desc(1, size)).unwrap();
    let cancel = Cancel::new();
    assert_eq!(
        lease.write(1, &[0; 40], &cancel),
        Err(UploadError::Incomplete)
    );
    assert_eq!(
        lease.write(0, &[0; 39], &cancel),
        Err(UploadError::Incomplete)
    );
    assert_eq!(
        lease.write(0, &[0; 440], &cancel),
        Err(UploadError::Incomplete)
    );
    assert_eq!(lease.write(0, &[0; 40], &cancel), Ok(()));
    assert_eq!(lease.finish(), Err(UploadError::Incomplete));
    setup.frame(u64::MAX);
    assert!(!setup.pool.resident(&key(1)));

    let too_wide = Size::new(setup.pool.limits().max_side + 1, 1);
    let begin = |size| setup.pool.begin(&desc(1, size)).map(drop);
    assert_eq!(begin(too_wide), Err(UploadError::TooLarge));
    assert!(matches!(begin(Size::new(0, 1)), Err(UploadError::Gpu(_))));
}

#[test]
fn a_model_takes_room_from_the_pictures() {
    let Some(setup) = setup(4 * MIB) else { return };
    let size = Size::new(512, 512);
    let model = setup.gpu.claim(2 * MIB);
    for id in 1..=3 {
        setup.add(id, size, TextureClass::Neighbour).unwrap();
    }
    assert_eq!(*setup.evicted.lock().unwrap(), [key(1)]);
    drop(model);
    for id in 4..=5 {
        setup.add(id, size, TextureClass::Neighbour).unwrap();
    }
    assert_eq!(*setup.evicted.lock().unwrap(), [key(1)]);
}

#[test]
fn the_least_wanted_textures_make_room() {
    // Three textures of 1 MiB fit.
    let Some(setup) = setup(3 * MIB) else { return };
    let size = Size::new(512, 512);
    setup.add(1, size, TextureClass::Pinned).unwrap();
    setup.add(2, size, TextureClass::Neighbour).unwrap();
    setup.add(3, size, TextureClass::Neighbour).unwrap();
    // A use makes 2 younger than 3.
    let held = setup.pool.texture(&key(2)).unwrap();
    setup.add(4, size, TextureClass::Neighbour).unwrap();
    assert_eq!(*setup.evicted.lock().unwrap(), [key(3)]);
    setup.pool.retire(&[key(4)]);
    setup.add(5, size, TextureClass::Pinned).unwrap();
    assert_eq!(*setup.evicted.lock().unwrap(), [key(3), key(4)]);
    setup.pool.reclassify(&key(2), TextureClass::Pinned);
    let refused = setup.add(6, size, TextureClass::Pinned);
    assert_eq!(refused, Err(UploadError::OverBudget));
    assert_eq!(setup.evicted.lock().unwrap().len(), 2);

    setup.pool.reclassify(&key(2), TextureClass::Idle);
    setup.add(7, size, TextureClass::Pinned).unwrap();
    assert!(!setup.pool.resident(&key(2)));
    let picture = read_back(&setup.gpu, held.view.texture());
    assert!(
        picture.pixels.iter().all(|p| *p == [2; 4]),
        "a held texture lives on"
    );
}

#[test]
fn thumbnails_stay_inside_their_budget() {
    let Some(setup) = setup(128 * MIB) else {
        return;
    };
    // Ten pages of pixels with 4 layers each fit into 64 MiB.
    let bucket = fm_core::ThumbBucket::Px640;
    let thumb = |id: u8| SurfaceKey {
        stage: SurfaceStage::Thumb(bucket),
        ..key(id)
    };
    let add = |id: u8| -> Result<(), UploadError> {
        let desc = TextureDesc {
            key: thumb(id),
            mips: false,
            class: TextureClass::Thumb,
            ..desc(id, Size::new(4, 4))
        };
        let mut lease = setup.pool.begin(&desc)?;
        lease.write(0, &[id; 64], &Cancel::new())?;
        lease.finish()
    };
    for id in 0..40 {
        add(id).unwrap();
    }
    assert_eq!(
        add(40),
        Err(UploadError::OverBudget),
        "all may be on screen"
    );
    setup.frame(u64::MAX);
    for _ in 0..3 {
        let layers = setup.pool.thumb_layers((1..40).map(|id| Some(thumb(id))));
        assert!(layers.iter().all(Option::is_some));
    }
    add(40).unwrap();
    assert_eq!(*setup.evicted.lock().unwrap(), [thumb(0)]);
    assert!(setup.pool.resident(&thumb(40)) && !setup.pool.resident(&thumb(0)));
}
