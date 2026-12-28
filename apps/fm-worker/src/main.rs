//! Decodes files whose formats are risky, for a program that must go on whatever is in them.

use std::process::ExitCode;
use std::sync::Arc;
use std::time::Instant;

use fm_core::{
    ByteSource, Cancel, DecodeCtx, DecodeError, DecodeReq, Decoded, FrameReader, ImageInfo,
    ImageReader, tune,
};
use fm_isolate::{Film, FilmAsk, Service};
use fm_video::{ExtractError, Films};

#[cfg(target_os = "macos")]
#[global_allocator]
static MEMORY: fm_isolate::Capped = fm_isolate::Capped;

fn main() -> ExitCode {
    fm_decode::allow_native();
    fm_isolate::run(Box::leak(Box::default()) as &Decoders)
}

#[derive(Default)]
struct Decoders {
    films: Films,
}

/// Reduces thumbnails before they go to the program.
struct Small(Box<dyn ImageReader>);

impl ImageReader for Small {
    fn info(&self) -> &ImageInfo {
        self.0.info()
    }

    fn turn_to(&mut self, page: u32, ctx: &DecodeCtx) -> Result<(), DecodeError> {
        self.0.turn_to(page, ctx)
    }

    fn preview(&mut self, least: u32, ctx: &DecodeCtx) -> Result<Option<Decoded>, DecodeError> {
        self.0.preview(least, ctx)
    }

    fn decode(&mut self, request: &DecodeReq, ctx: &DecodeCtx) -> Result<Decoded, DecodeError> {
        fm_decode::decode_small(&mut *self.0, request, ctx)
    }

    fn frames(self: Box<Self>) -> Option<Box<dyn FrameReader>> {
        self.0.frames()
    }
}

impl Service for Decoders {
    fn prepare(&self, libmpv: &str) {
        fm_video::use_library(libmpv.into());
    }

    fn open(
        &self,
        file: Arc<dyn ByteSource>,
        name: Option<&str>,
        ctx: &DecodeCtx,
    ) -> Result<(&'static str, Box<dyn ImageReader>), DecodeError> {
        #[cfg(debug_assertions)]
        misbehave(&*file);
        let opened = fm_decode::open(&file, name, ctx)?;
        Ok((opened.decoder.0, Box::new(Small(opened.reader))))
    }

    fn film(
        &self,
        file: Arc<dyn ByteSource>,
        ask: &FilmAsk,
        cancel: &Cancel,
    ) -> Result<Film, DecodeError> {
        tune::VIDEO_FRAME_AT.set(ask.place);
        let start = Instant::now();
        let made = self
            .films
            .still_from(file, &ask.extension, ask.is_song, ask.edge, cancel);
        let (still, times) = made.map_err(|error| match error {
            ExtractError::Cancelled => DecodeError::Cancelled,
            ExtractError::TimedOut(_) => DecodeError::TimedOut,
            ExtractError::NoPicture => DecodeError::NoPicture,
            error => DecodeError::damaged(error.to_string()),
        })?;
        tracing::debug!(took = ?start.elapsed(), "a film");
        Ok(Film {
            pixels: still.pixels,
            orientation: still.orientation,
            full_size: still.full_size,
            duration: still.duration,
            steps: [times.open, times.seek, times.decode, times.scale],
        })
    }
}

/// What a damaged file could do to a decoder. Tests write these words into a picture, and only a
/// program that is being developed knows them.
#[cfg(debug_assertions)]
fn misbehave(file: &dyn ByteSource) {
    let mut head = [0; 256];
    let read = file.read_at(0, &mut head, &Cancel::new()).unwrap_or(0);
    let head = String::from_utf8_lossy(&head[..read]);
    let Some((_, word)) = head.split_once("fastmedia-test:") else {
        return;
    };
    let word = word.split(|sign: char| !sign.is_ascii_alphabetic()).next();
    match word.unwrap_or_default() {
        "abort" => std::process::abort(),
        "hang" => loop {
            std::thread::sleep(std::time::Duration::from_secs(1));
        },
        "alloc" => {
            // Ends the process like any allocation that fails and is not expected to.
            let mut taken = Vec::new();
            loop {
                taken.push(vec![1_u8; 256 << 20]);
            }
        }
        "overflow" => _ = std::hint::black_box(deeper(0)),
        "write" => {
            let place = std::env::temp_dir().join("fastmedia-worker-test.txt");
            let written = std::fs::write(&place, "a worker may not do this").is_ok();
            // A picture that opens tells the test that nothing was written.
            if written {
                let _ = std::fs::remove_file(place);
                std::process::abort();
            }
        }
        _ => {}
    }
}

#[cfg(debug_assertions)]
fn deeper(level: u64) -> u64 {
    let room = std::hint::black_box([level; 512]);
    if level == u64::MAX {
        return 0;
    }
    deeper(level + 1).wrapping_add(room[1])
}
