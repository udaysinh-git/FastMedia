//! HEIC, AVIF and WebP thumbnails through FFmpeg, whose decoders are several times as fast as those
//! in Rust. Every tile is reduced right after it is decoded, so the whole picture is never in
//! memory. All of this gives `None` when FFmpeg is missing or a file is out of the ordinary, and
//! the usual decoder takes over.

use std::borrow::Cow;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use fm_core::{Alpha, DecodeCtx, ImageInfo, Orientation, PixelBuf, PixelFormat, Size};
use fm_ffmpeg_sys::{Colors, Library, Scaled, StillCodec, StillDecoder};
use heifer_isobmff::HeifFile;
use heifer_isobmff::boxes::{ColorInfo as FileColor, Property};

use crate::thumb::{fitted, turned};

static ALLOWED: AtomicBool = AtomicBool::new(false);

/// From now on this process may give files to the C code of FFmpeg. Only for the worker, which can be
/// lost.
pub fn allow_native() {
    ALLOWED.store(true, Ordering::Relaxed);
}

fn library() -> Option<&'static Library> {
    if !cfg!(test) && !ALLOWED.load(Ordering::Relaxed) {
        return None;
    }
    Library::get().ok()
}

/// Several pictures are decoded at the same time, so one does not take all cores.
const THREADS: usize = 4;

/// The picture of a HEIC or AVIF file, upright and with a long edge of at least `edge` when the
/// file has that many pixels.
pub fn heif(bytes: &[u8], info: &ImageInfo, edge: u32, ctx: &DecodeCtx) -> Option<PixelBuf> {
    if info.alpha != Alpha::Opaque {
        return None;
    }
    let library = library()?;
    let file = HeifFile::parse(bytes).ok()?;
    let id = file.primary_id;
    let turns = turns(&file, id)?;
    let kind = &file.item(id).ok()?.item_type.0;
    let (tiles, columns, full) = if kind == b"grid" {
        let grid = file.grid(id).ok()?;
        let tiles = file.referenced_items(id, b"dimg");
        if tiles.len() != usize::from(grid.columns) * usize::from(grid.rows) {
            return None;
        }
        let full = Size::new(grid.output_width, grid.output_height);
        (tiles.to_vec(), u32::from(grid.columns), full)
    } else {
        let (width, height) = file.image_size(id).ok()??;
        (vec![id], 1, Size::new(width, height))
    };
    let first = *tiles.first()?;
    let codec = match &file.item(first).ok()?.item_type.0 {
        b"hvc1" => StillCodec::Hevc,
        b"av01" => StillCodec::Av1,
        _ => return None,
    };
    let (width, height) = file.image_size(first).ok()??;
    let tile = Size::new(width, height);
    if tile.is_empty() || full.is_empty() {
        return None;
    }
    let is_grid = kind == b"grid";
    // The parts have to meet without a gap, so all of them shrink by a number that divides them.
    let factor = [16, 8, 4, 2, 1].into_iter().find(|factor| {
        full.long_edge() / factor >= edge && width % factor == 0 && height % factor == 0
    });
    let (small, whole) = if is_grid {
        let factor = factor.unwrap_or(1);
        let less = |side: u32| (side / factor).max(1);
        (
            Size::new(less(width), less(height)),
            Size::new(less(full.width), less(full.height)),
        )
    } else {
        let small = fitted(full, edge);
        (small, small)
    };
    let rows = u32::try_from(tiles.len()).ok()? / columns;
    if small.width.checked_mul(columns)? < whole.width
        || small.height.checked_mul(rows)? < whole.height
    {
        return None;
    }
    let is_deep = info.bits_per_channel > 8;
    let outer = colors(&file, id);
    let (cancel, limits) = (ctx.cancel, ctx.limits);
    let one = |decoder: &mut StillDecoder, index: usize| -> Option<Scaled> {
        DecodeCtx::new(cancel, limits).check().ok()?;
        let id = tiles[index];
        if is_grid && (!turns_nothing(&file, id) || file.image_size(id).ok()?? != (width, height)) {
            return None;
        }
        let data = match codec {
            StillCodec::Hevc => Cow::Owned(file.hevc_bitstream(id).ok()?),
            _ => {
                let data = file.item_data(id).ok()?;
                let config = file.av1_config(id).ok()??.config_obus;
                Cow::Owned([&config[..], &data[..]].concat())
            }
        };
        let own = colors(&file, id);
        let colors = Colors {
            space: own.space.or(outer.space),
            is_full_range: own.is_full_range.or(outer.is_full_range),
        };
        // Matrices that swscale has no numbers for.
        if !matches!(colors.space, None | Some(1 | 2 | 5 | 6 | 9)) {
            return None;
        }
        let frame = decoder.picture(&data, colors).ok()??;
        if frame.size() != [width, height] {
            return None;
        }
        frame.scaled([small.width, small.height], is_deep).ok()
    };

    // Either many tiles at the same time, or many rows of the only one.
    let workers = tiles.len().min(THREADS);
    let next = AtomicUsize::new(0);
    let made = Mutex::new(Vec::new());
    let work = || -> Option<()> {
        let mut decoder = StillDecoder::open(library, codec, THREADS / workers).ok()?;
        loop {
            let index = next.fetch_add(1, Ordering::Relaxed);
            if index >= tiles.len() {
                return Some(());
            }
            let Some(part) = one(&mut decoder, index) else {
                // Nobody needs the others.
                next.store(tiles.len(), Ordering::Relaxed);
                return None;
            };
            made.lock()
                .unwrap_or_else(|e| e.into_inner())
                .push((index, part));
        }
    };
    std::thread::scope(|scope| {
        for _ in 1..workers {
            scope.spawn(work);
        }
        work();
    });
    let made = made.into_inner().unwrap_or_else(|e| e.into_inner());
    if made.len() != tiles.len() {
        return None;
    }

    let mut out = canvas(info, whole, is_deep)?;
    let texel = out.format.block_bytes() as usize;
    let stride = out.stride as usize;
    for (index, part) in made {
        let index = index as u32;
        let (left, top) = (
            index % columns * small.width,
            index / columns * small.height,
        );
        let count = small.width.min(whole.width.saturating_sub(left)) as usize * texel;
        let lines = out.bytes_mut().chunks_exact_mut(stride).skip(top as usize);
        for (line, row) in lines.zip(part.rows().take(small.height as usize)) {
            if count > 0 {
                line[left as usize * texel..][..count].copy_from_slice(&row[..count]);
            }
        }
    }
    let upright = turns.into_iter().try_fold(out, turned);
    upright.ok().map(|mut pixels| {
        // A turn keeps the pixels only.
        pixels.color = info.color.clone();
        pixels.color_assumed = info.color_assumed;
        pixels
    })
}

/// The picture of a WebP file with a loss and without transparent pixels.
pub fn webp(bytes: &[u8], info: &ImageInfo, edge: u32, ctx: &DecodeCtx) -> Option<PixelBuf> {
    if info.alpha != Alpha::Opaque {
        return None;
    }
    let data = webp_frame(bytes)?;
    let library = library()?;
    ctx.check().ok()?;
    let mut decoder = StillDecoder::open(library, StillCodec::Vp8, 1).ok()?;
    let colors = Colors {
        space: Some(5),
        is_full_range: Some(false),
    };
    let frame = decoder.picture(data, colors).ok()??;
    if frame.size() != [info.size.width, info.size.height] {
        return None;
    }
    let small = fitted(info.size, edge);
    let scaled = frame.scaled([small.width, small.height], false).ok()?;
    let mut out = canvas(info, small, false)?;
    let stride = out.stride as usize;
    for (line, row) in out.bytes_mut().chunks_exact_mut(stride).zip(scaled.rows()) {
        line.copy_from_slice(row);
    }
    Some(out)
}

/// The data of the only frame. `None` for animations, and for files without a loss.
pub(crate) fn webp_frame(bytes: &[u8]) -> Option<&[u8]> {
    if !bytes.starts_with(b"RIFF") || bytes.get(8..12)? != b"WEBP" {
        return None;
    }
    let mut rest = &bytes[12..];
    loop {
        let (name, after) = rest.split_first_chunk::<4>()?;
        let (length, after) = after.split_first_chunk::<4>()?;
        let length = usize::try_from(u32::from_le_bytes(*length)).ok()?;
        let body = after.get(..length)?;
        match name {
            b"VP8 " => return Some(body),
            b"VP8L" | b"ANIM" | b"ALPH" => return None,
            _ => {}
        }
        // Chunks have an even length.
        rest = after.get(length.checked_add(length % 2)?..)?;
    }
}

fn canvas(info: &ImageInfo, size: Size, is_deep: bool) -> Option<PixelBuf> {
    let format = if is_deep {
        PixelFormat::Rgba16
    } else {
        PixelFormat::Rgba8
    };
    let mut pixels = PixelBuf::new(format, size, Alpha::Opaque).ok()?;
    pixels.color = info.color.clone();
    pixels.color_assumed = info.color_assumed;
    Some(pixels)
}

/// What turns the pixels of an item upright, in this order. `None` when a part is cut off.
pub(crate) fn turns(file: &HeifFile, id: u32) -> Option<Vec<Orientation>> {
    let mut turns = Vec::new();
    for property in file.item_properties(id).ok()? {
        turns.push(match property {
            Property::CleanAperture { .. } => return None,
            // Against the clock.
            Property::Rotation(1) => Orientation::Rotate270,
            Property::Rotation(2) => Orientation::Rotate180,
            Property::Rotation(3) => Orientation::Rotate90,
            Property::Mirror(true) => Orientation::FlipV,
            Property::Mirror(false) => Orientation::FlipH,
            _ => continue,
        });
    }
    Some(turns)
}

fn turns_nothing(file: &HeifFile, id: u32) -> bool {
    turns(file, id).is_some_and(|turns| turns.is_empty())
}

fn colors(file: &HeifFile, id: u32) -> Colors {
    let Ok(mut properties) = file.item_properties(id) else {
        return Colors::default();
    };
    let found = properties.find_map(|property| match property {
        Property::Color(FileColor::Nclx {
            matrix, full_range, ..
        }) => Some((i32::from(*matrix), *full_range)),
        _ => None,
    });
    Colors {
        space: found.map(|(matrix, _)| matrix),
        is_full_range: found.map(|(_, full)| full),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use fm_core::{ByteSource, Cancel, Limits};
    use fm_testkit::{corpus, corpus_bytes};

    use super::*;

    /// The thumbnail of FFmpeg beside the one of the usual decoders.
    #[test]
    fn both_ways_give_the_same_thumbnail() {
        if Library::get().is_err() {
            return;
        }
        let (cancel, limits) = (Cancel::new(), Limits::for_thumbnail());
        let ctx = DecodeCtx::new(&cancel, &limits);
        for name in ["photo.heic", "photo.avif", "lossy.webp"] {
            let source: Arc<dyn ByteSource> = corpus(name);
            let mut opened = crate::open(&source, Some(name), &ctx).unwrap();
            let info = opened.reader.info().clone();
            let bytes = corpus_bytes(name);
            let open = Limits::for_open();
            let whole = DecodeCtx::new(&cancel, &open);
            let usual = opened.reader.decode(&fm_core::DecodeReq::FULL, &whole);
            let size = Size::new(32, 32);
            let usual = crate::resize(&usual.unwrap().base, size, &ctx).unwrap();
            // The usual decoder places the colour samples of HEIC half a pixel to the left, which
            // moves the coloured grain of this small picture. Brightness and tint have to agree.
            // The scaler averages the numbers of the file and not the light, so the halves may differ
            // a little more.
            for (part, allowed) in [(1, 2.5), (2, 4.0)] {
                let edge = info.size.long_edge() / part;
                let found = if name.ends_with("webp") {
                    webp(&bytes, &info, edge, &ctx)
                } else {
                    heif(&bytes, &info, edge, &ctx)
                };
                let found = found.expect(name);
                assert_eq!(found.size().long_edge(), edge, "{name}");
                assert_eq!(found.color, info.color);
                let found = crate::resize(&found, size, &ctx).unwrap();
                assert_eq!(usual.format, found.format, "{name}");
                let (mut light, mut tint) = (0.0, [0.0; 3]);
                let (usual, _) = usual.bytes().as_chunks::<4>();
                let (found, _) = found.bytes().as_chunks::<4>();
                for (a, b) in usual.iter().zip(found) {
                    let off = [0, 1, 2].map(|i| f64::from(a[i]) - f64::from(b[i]));
                    light += (0.2126 * off[0] + 0.7152 * off[1] + 0.0722 * off[2]).abs();
                    for (sum, off) in tint.iter_mut().zip(off) {
                        *sum += off;
                    }
                }
                let count = found.len() as f64;
                let (light, tint) = (light / count, tint.map(|sum| (sum / count).abs()));
                let is_close = light < allowed && tint.iter().all(|off| *off < allowed);
                assert!(is_close, "{name} with 1/{part}: {light}, {tint:?}");
            }
        }
    }

    #[test]
    fn only_simple_webp_files_have_a_frame() {
        assert!(webp_frame(&corpus_bytes("lossy.webp")).is_some());
        for name in [
            "lossless.webp",
            "animated.webp",
            "lossy-alpha.webp",
            "a.jpg",
        ] {
            assert!(webp_frame(&corpus_bytes(name)).is_none(), "{name}");
        }
    }

    #[test]
    fn damaged_files_are_left_to_the_usual_decoder() {
        let (cancel, limits) = (Cancel::new(), Limits::for_thumbnail());
        let ctx = DecodeCtx::new(&cancel, &limits);
        let source: Arc<dyn ByteSource> = corpus("photo.heic");
        let info = crate::open(&source, None, &ctx).unwrap();
        let info = info.reader.info().clone();
        let bytes = corpus_bytes("photo.heic");
        for end in (0..bytes.len() / 2).step_by(bytes.len() / 40 + 1) {
            assert!(heif(&bytes[..end], &info, 40, &ctx).is_none(), "{end}");
        }
    }
}
