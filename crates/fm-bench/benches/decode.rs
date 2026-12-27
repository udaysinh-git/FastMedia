//! Experiment E1: decode time per format, size and scale.
//!
//! Run with `cargo bench -p fm-bench --bench decode`. The large JPEGs are built from
//! `corpus/tile.jpg`. With `FM_BENCH_FILES` set to a folder they are also written there, so that
//! other decoders can be timed with the same files.

use std::hint::black_box;
use std::sync::Arc;
use std::time::Duration;

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use fm_core::{
    ByteSource, Cancel, DecodeCtx, DecodeReq, Decoded, Limits, MemorySource, PixelStorage, Size,
};
use fm_testkit::corpus_bytes;

const TILE: Size = Size::new(640, 480);

/// A baseline JPEG that repeats the tile `across` times and `down` times.
///
/// The tile has a restart marker after every row of MCUs, and nothing carries over a marker.
/// Rows of the tile can therefore be copied one after the other, with new numbers in the markers.
fn repeat_tile(tile: &[u8], across: usize, down: usize) -> Vec<u8> {
    let find = |marker: u8| {
        let at = tile.windows(2).position(|w| w == [0xff, marker]);
        at.expect("a marker of a baseline JPEG")
    };
    let (frame, scan) = (find(0xc0), find(0xda));
    let header_len = usize::from(u16::from_be_bytes([tile[scan + 2], tile[scan + 3]]));
    let data = scan + 2 + header_len;
    let mut file = tile[..data].to_vec();
    let side = |tiles: usize, side: u32| (tiles as u16 * side as u16).to_be_bytes();
    file[frame + 5..frame + 7].copy_from_slice(&side(down, TILE.height));
    file[frame + 7..frame + 9].copy_from_slice(&side(across, TILE.width));

    let mut rows = Vec::new();
    let mut start = data;
    for at in data..tile.len() - 1 {
        if tile[at] == 0xff && matches!(tile[at + 1], 0xd0..=0xd7 | 0xd9) {
            rows.push(&tile[start..at]);
            start = at + 2;
        }
    }
    let mut segments = 0;
    for _ in 0..down {
        for row in &rows {
            for _ in 0..across {
                if segments > 0 {
                    file.extend([0xff, 0xd0 + ((segments - 1) % 8) as u8]);
                }
                file.extend(*row);
                segments += 1;
            }
        }
    }
    file.extend([0xff, 0xd9]);
    file
}

fn decode(source: &Arc<dyn ByteSource>, name: &str, req: &DecodeReq) -> Decoded {
    let (cancel, mut limits) = (Cancel::new(), Limits::for_open());
    limits.deadline += Duration::from_secs(60);
    let ctx = DecodeCtx::new(&cancel, &limits);
    let mut opened = fm_decode::open(source, Some(name), &ctx).expect("a readable header");
    opened.reader.decode(req, &ctx).expect("a whole picture")
}

fn jpeg(c: &mut Criterion) {
    let tile = corpus_bytes("tile.jpg");
    let mut group = c.benchmark_group("jpeg");
    group.sample_size(20);
    for (name, across, down) in [("12mp", 7, 6), ("24mp", 9, 9), ("60mp", 14, 14)] {
        let file = repeat_tile(&tile, across, down);
        if let Some(folder) = std::env::var_os("FM_BENCH_FILES") {
            let path = std::path::Path::new(&folder).join(format!("{name}.jpg"));
            std::fs::write(path, &file).expect("a folder that can be written");
        }
        let full = Size::new(TILE.width * across as u32, TILE.height * down as u32);
        let source: Arc<dyn ByteSource> = Arc::new(MemorySource::new(file));
        group.throughput(Throughput::Elements(full.pixels()));
        for (scale, eighths) in [("full", 8), ("4of8", 4), ("2of8", 2), ("1of8", 1)] {
            let size = Size::new(full.width * eighths / 8, full.height * eighths / 8);
            let req = DecodeReq::fit(size);
            assert_eq!(decode(&source, name, &req).base.size(), size);
            group.bench_function(format!("{name}/{scale}"), |b| {
                b.iter(|| decode(black_box(&source), name, &req));
            });
        }
    }
    group.finish();
}

fn other_formats(c: &mut Criterion) {
    let mut group = c.benchmark_group("small");
    for name in [
        "c.png",
        "lossy.webp",
        "lossless.webp",
        "still.gif",
        "rgb24.bmp",
        "rgb.qoi",
        "rgb.tga",
        "rgb.ppm",
        "small.hdr",
    ] {
        let source: Arc<dyn ByteSource> = Arc::new(MemorySource::new(corpus_bytes(name)));
        let size = decode(&source, name, &DecodeReq::FULL).base.size();
        group.throughput(Throughput::Elements(size.pixels()));
        group.bench_function(name, |b| {
            b.iter(|| decode(black_box(&source), name, &DecodeReq::FULL));
        });
    }
    group.finish();
}

/// Clearing the memory of a picture and reducing a canvas sized one to a thumbnail.
fn memory_and_resize(c: &mut Criterion) {
    c.bench_function("zeroed/24mp", |b| {
        b.iter(|| PixelStorage::zeroed(black_box(96 << 20)).expect("96 MB"));
    });
    let source: Arc<dyn ByteSource> = Arc::new(MemorySource::new(repeat_tile(
        &corpus_bytes("tile.jpg"),
        3,
        3,
    )));
    let canvas = decode(&source, "canvas", &DecodeReq::FULL).base;
    for (name, size) in [("512", Size::new(512, 384)), ("256", Size::new(256, 192))] {
        c.bench_function(&format!("resize/1920x1440/{name}"), |b| {
            b.iter(|| {
                let (cancel, limits) = (Cancel::new(), Limits::for_open());
                let ctx = DecodeCtx::new(&cancel, &limits);
                fm_decode::resize(black_box(&canvas), size, &ctx).expect("a smaller picture")
            });
        });
    }
}

criterion_group!(benches, jpeg, other_formats, memory_and_resize);
criterion_main!(benches);
