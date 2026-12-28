//! PDF through `hayro`, which draws a page at any size.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, LazyLock};
use std::thread;
use std::time::Duration;

use fm_core::{
    Alpha, ByteSource, ColorInfo, DecodeCtx, DecodeError, DecodeReq, Decoded, Decoder, DecoderCaps,
    DecoderId, FormatId, ImageInfo, ImageReader, PixelFormat, Quality, Size, Target,
};
use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::{DecryptionError, LoadPdfError, Pdf};
use hayro::vello_cpu::Pixmap;
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{PixmapSettings, RenderCache, RenderSettings, render};

use super::no_page;
use crate::buffer::rgba8;
use crate::input;
use crate::rows::{no_regions, still};

const FORMAT: FormatId = FormatId::Pdf;
/// Pixels of the full page per point of 1/72 inch, which gives 288 dpi.
const SCALE: f32 = 4.0;
/// Limits for the long side of the full page, for posters and for stamps.
const LONG: (f32, f32) = (1024.0, 6144.0);
/// Threads that draw. One that nobody can stop keeps its place.
const THREADS: usize = 8;
/// Pages nest their contents.
const STACK: usize = 16 << 20;
const LOOK_AGAIN: Duration = Duration::from_millis(20);

pub struct PdfPages;

impl Decoder for PdfPages {
    fn id(&self) -> DecoderId {
        DecoderId("pdf.hayro")
    }

    fn formats(&self) -> &'static [FormatId] {
        &[FORMAT]
    }

    fn caps(&self) -> DecoderCaps {
        DecoderCaps::SCALED | DecoderCaps::PAGES
    }

    fn open(
        &self,
        src: Arc<dyn ByteSource>,
        ctx: &DecodeCtx,
    ) -> Result<Box<dyn ImageReader>, DecodeError> {
        let bytes = Arc::new(input::read_whole(&*src, ctx)?);
        let opened = apart(ctx, move || -> Result<_, DecodeError> {
            let pdf = Pdf::new(bytes).map_err(load_error)?;
            let count = u32::try_from(pdf.pages().len()).unwrap_or(u32::MAX);
            Ok((Arc::new(pdf), count))
        })?;
        let (pdf, count) = opened?;
        if count == 0 {
            return Err(DecodeError::damaged("the document has no pages"));
        }
        let mut reader = PdfReader {
            pdf,
            page: 0,
            info: ImageInfo {
                color: ColorInfo::Srgb,
                color_assumed: false,
                pages: count,
                ..still(FORMAT, Size::default(), Alpha::Opaque)
            },
        };
        reader.turn_to(0, ctx)?;
        Ok(Box::new(reader))
    }
}

fn load_error(error: LoadPdfError) -> DecodeError {
    match error {
        LoadPdfError::Decryption(DecryptionError::PasswordProtected) => DecodeError::NeedsPassword,
        LoadPdfError::Decryption(error) => DecodeError::unsupported(FORMAT, error.to_string()),
        LoadPdfError::Invalid => DecodeError::damaged("the document cannot be read"),
    }
}

static DRAWING: AtomicUsize = AtomicUsize::new(0);

struct Place;

impl Place {
    fn take() -> Option<Self> {
        let more = |count| (count < THREADS).then_some(count + 1);
        let taken = DRAWING.try_update(Ordering::Relaxed, Ordering::Relaxed, more);
        taken.is_ok().then_some(Self)
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        DRAWING.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Runs `f` on a thread of its own. The crate looks neither at a deadline nor at a cancel, so after
/// one of them its thread is left alone and its result is dropped.
fn apart<T: Send + 'static>(
    ctx: &DecodeCtx,
    f: impl FnOnce() -> T + Send + 'static,
) -> Result<T, DecodeError> {
    let place = loop {
        ctx.check()?;
        match Place::take() {
            Some(place) => break place,
            None => thread::sleep(LOOK_AGAIN),
        }
    };
    let (send, receive) = mpsc::channel();
    let thread = thread::Builder::new()
        .name("pdf".into())
        .stack_size(STACK)
        .spawn(move || {
            let _place = place;
            let result = catch_unwind(AssertUnwindSafe(f));
            // Nobody listens after a cancel.
            let _ = send.send(result);
        });
    thread.map_err(fm_core::VfsError::from)?;
    loop {
        match receive.recv_timeout(LOOK_AGAIN) {
            Ok(Ok(value)) => return Ok(value),
            Ok(Err(_)) | Err(RecvTimeoutError::Disconnected) => return Err(DecodeError::Crashed),
            Err(RecvTimeoutError::Timeout) => ctx.check()?,
        }
    }
}

struct PdfReader {
    pdf: Arc<Pdf>,
    page: u32,
    info: ImageInfo,
}

/// The size of the full page in pixels.
fn full_size(width: f32, height: f32) -> Option<Size> {
    let long = width.max(height);
    if !(width >= 1.0 && height >= 1.0 && long.is_finite()) {
        return None;
    }
    let scale = SCALE.max(LONG.0 / long).min(LONG.1 / long);
    let side = |side: f32| (side * scale).round().max(1.0) as u32;
    Some(Size::new(side(width), side(height)))
}

/// The largest page inside of the area. Not larger than the full one.
fn fitted(full: Size, most: Size) -> Size {
    let scale = |full: u32, most: u32| f64::from(most.max(1)) / f64::from(full.max(1));
    let scale = scale(full.width, most.width).min(scale(full.height, most.height));
    let side = |side: u32| (f64::from(side) * scale).ceil().max(1.0) as u32;
    if scale >= 1.0 {
        full
    } else {
        Size::new(side(full.width), side(full.height))
    }
}

fn draw(pdf: &Pdf, page: u32, size: Size) -> Option<Pixmap> {
    static SETTINGS: LazyLock<InterpreterSettings> = LazyLock::new(InterpreterSettings::default);
    let page = pdf.pages().get(page as usize)?;
    let (width, height) = page.render_dimensions();
    // The crate cuts off what is behind the point.
    let scale = |pixels: u32, side: f32| (pixels as f32 + 0.05) / side;
    let pixels = PixmapSettings {
        x_scale: scale(size.width, width),
        y_scale: scale(size.height, height),
        bg_color: WHITE,
    };
    let (cache, settings) = (RenderCache::new(), RenderSettings::default());
    Some(render(page, &cache, &SETTINGS, &settings, &pixels))
}

impl ImageReader for PdfReader {
    fn info(&self) -> &ImageInfo {
        &self.info
    }

    fn turn_to(&mut self, page: u32, _: &DecodeCtx) -> Result<(), DecodeError> {
        let found = self.pdf.pages().get(page as usize);
        let (width, height) = found.ok_or_else(|| no_page(page))?.render_dimensions();
        let size = full_size(width, height);
        self.info.size = size.ok_or_else(|| DecodeError::damaged("the page has no size"))?;
        self.page = page;
        Ok(())
    }

    fn preview(&mut self, _: u32, _: &DecodeCtx) -> Result<Option<Decoded>, DecodeError> {
        Ok(None)
    }

    fn decode(&mut self, req: &DecodeReq, ctx: &DecodeCtx) -> Result<Decoded, DecodeError> {
        ctx.check()?;
        self.turn_to(req.page, ctx)?;
        let full = self.info.size;
        let (size, quality) = match req.target {
            Target::Region { .. } => return Err(no_regions(FORMAT)),
            Target::Full => (full, Quality::Full),
            Target::Fit { width, height } => {
                let size = fitted(full, Size::new(width, height));
                let is_full = size == full;
                (size, if is_full { Quality::Full } else { Quality::Fit })
            }
        };
        // The pixels of the crate and ours.
        let bytes = PixelFormat::Rgba8.bytes(size);
        ctx.limits.check_output(bytes.saturating_mul(2))?;
        input::probe(bytes)?;
        let (pdf, page) = (Arc::clone(&self.pdf), self.page);
        let picture = apart(ctx, move || draw(&pdf, page, size))?;
        let picture = picture.ok_or_else(|| no_page(page))?;
        // The paper is white, so nothing shines through.
        let drawn = Size::new(picture.width().into(), picture.height().into());
        let base = rgba8(&self.info, drawn, picture.data_as_u8_slice())?;
        Ok(Decoded {
            base: Arc::new(base),
            gain_map: None,
            second_eye: None,
            orientation: self.info.orientation,
            full_size: full,
            quality,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_have_a_size_in_pixels() {
        assert_eq!(full_size(595.0, 842.0), Some(Size::new(2380, 3368)));
        assert_eq!(full_size(3000.0, 6000.0), Some(Size::new(3072, 6144)));
        assert_eq!(full_size(10.0, 20.0), Some(Size::new(512, 1024)));
        assert_eq!(full_size(f32::NAN, 20.0), None);
        let small = fitted(Size::new(2380, 3368), Size::new(500, 842));
        assert_eq!(small, Size::new(500, 708));
    }
}
