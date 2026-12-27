use std::num::NonZero;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use fm_core::{
    Alpha, ByteSource, Cancel, DecodeCtx, DecodeError, DecodeReq, FormatId, Limits, MemorySource,
    PixelBuf, PixelFormat, Size,
};

pub type Pixels = Result<Arc<PixelBuf>, DecodeError>;

/// A picture of a model that waits for its decoder.
pub struct Job {
    /// Some formats are known by their name only.
    pub name: String,
    pub bytes: Result<Vec<u8>, DecodeError>,
}

/// Decodes on several threads. The answers are in the order of the jobs.
pub fn decode_all(jobs: Vec<Job>, cancel: &Cancel) -> Vec<Pixels> {
    // Many large textures would not fit into the memory of the GPU.
    let edge = match jobs.len() {
        0..=8 => 4096,
        9..=64 => 2048,
        _ => 1024,
    };
    let count = jobs.len();
    let threads = std::thread::available_parallelism().map_or(1, NonZero::get);
    let slots: Vec<_> = jobs
        .into_iter()
        .map(|job| Mutex::new((Some(job), None)))
        .collect();
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..threads.min(count).min(8) {
            scope.spawn(|| {
                while let Some(slot) = slots.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let job = slot.lock().unwrap_or_else(PoisonError::into_inner).0.take();
                    let pixels = job.map(|job| {
                        let name = job.name;
                        job.bytes
                            .and_then(|bytes| decode(bytes, &name, edge, cancel))
                    });
                    slot.lock().unwrap_or_else(PoisonError::into_inner).1 = pixels;
                }
            });
        }
    });
    let done = slots.into_iter().map(|slot| {
        let (_, pixels) = slot.into_inner().unwrap_or_else(PoisonError::into_inner);
        pixels.unwrap_or(Err(DecodeError::Crashed))
    });
    done.collect()
}

fn decode(bytes: Vec<u8>, name: &str, edge: u32, cancel: &Cancel) -> Pixels {
    let source: Arc<dyn ByteSource> = Arc::new(MemorySource::new(bytes));
    let limits = Limits {
        deadline: Instant::now() + Duration::from_secs(60),
        ..Limits::for_open()
    };
    let ctx = DecodeCtx::new(cancel, &limits);
    let mut opened = fm_decode::open(&source, Some(name), &ctx)?;
    let decoded = match opened.reader.decode(&DecodeReq::FULL, &ctx) {
        Err(DecodeError::Damaged {
            partial: Some(partial),
            ..
        }) => *partial,
        result => result?,
    };
    let mut pixels = decoded.base;
    let size = pixels.size();
    let long = size.long_edge();
    if long > edge {
        let side = |side: u32| (u64::from(side) * u64::from(edge) / u64::from(long)).max(1) as u32;
        let small = Size::new(side(size.width), side(size.height));
        pixels = Arc::new(fm_decode::resize(&pixels, small, &ctx)?);
    }
    let row = pixels.width as usize * 4;
    if pixels.format == PixelFormat::Rgba8 && pixels.stride as usize == row {
        return Ok(pixels);
    }
    to_rgba8(&pixels).map(Arc::new)
}

/// The upper half of a value with 16 bits.
fn high(bytes: &[u8], at: usize) -> u8 {
    (u16::from_ne_bytes([bytes[at], bytes[at + 1]]) >> 8) as u8
}

/// The values stay as the file has them, since a normal map is no colour.
fn to_rgba8(pixels: &PixelBuf) -> Result<PixelBuf, DecodeError> {
    let texel: fn(&[u8]) -> [u8; 4] = match pixels.format {
        PixelFormat::Rgba8 => |t| [t[0], t[1], t[2], t[3]],
        PixelFormat::Gray8 => |t| [t[0], t[0], t[0], 255],
        PixelFormat::Rgba16 => |t| [high(t, 0), high(t, 2), high(t, 4), high(t, 6)],
        PixelFormat::Gray16 => |t| [high(t, 0), high(t, 0), high(t, 0), 255],
        _ => {
            let detail = "textures with these pixels are not read yet";
            return Err(DecodeError::unsupported(FormatId::Unknown, detail));
        }
    };
    let size = pixels.size();
    let mut out = PixelBuf::new(PixelFormat::Rgba8, size, pixels.alpha)?;
    let bytes = pixels.format.block_bytes() as usize;
    let row = size.width as usize * 4;
    for (y, line) in (0..size.height).zip(out.bytes_mut().chunks_exact_mut(row.max(1))) {
        let from = pixels.row(y).chunks_exact(bytes);
        for (from, to) in from.zip(line.as_chunks_mut::<4>().0) {
            *to = texel(from);
        }
    }
    Ok(out)
}

/// Whether some texel lets the background through.
pub fn has_alpha(pixels: &PixelBuf) -> bool {
    pixels.alpha == Alpha::Straight
        && pixels
            .bytes()
            .as_chunks::<4>()
            .0
            .iter()
            .any(|texel| texel[3] < 250)
}
