use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, OnceLock};

use fm_core::{
    ByteSource, DecodeCtx, DecodeError, DecodeReq, Decoded, Decoder, DecoderId, FormatId,
    FrameReader, ImageInfo, ImageReader, Sniffed, TileSource, sniff,
};

use crate::bmp::Bmp;
#[cfg(feature = "documents")]
use crate::document::{Comic, PdfPages};
use crate::exr::Exr;
use crate::gif::Gif;
use crate::hdr::Hdr;
use crate::heif::Heif;
use crate::ico::Ico;
use crate::input;
use crate::jpeg::ZuneJpeg;
use crate::jxl::Jxl;
use crate::png::Png;
use crate::pnm::Pnm;
use crate::psd::Psd;
use crate::qoi::Qoi;
use crate::raw::Raw;
use crate::svg::Svg;
use crate::texture::{Dds, Ktx2};
use crate::tga::Tga;
use crate::tiff::Tiff;
use crate::webp::WebP;

/// All decoders. Where two know the same format, the first one is tried first.
static DECODERS: &[&dyn Decoder] = &[
    &ZuneJpeg,
    &Png,
    &WebP,
    &Gif,
    &Bmp,
    &Ico,
    &Tga,
    &Pnm,
    &Qoi,
    &Hdr,
    &Heif,
    &Jxl,
    &Raw,
    &Tiff,
    &Psd,
    &Exr,
    &Svg,
    &Dds,
    &Ktx2,
    #[cfg(feature = "documents")]
    &Comic,
    #[cfg(feature = "documents")]
    &PdfPages,
];

/// Decoders for a format, in the order to try them.
pub fn decoders(format: FormatId) -> impl Iterator<Item = &'static dyn Decoder> {
    DECODERS
        .iter()
        .copied()
        .filter(move |d| d.formats().contains(&format))
}

pub struct Opened {
    pub sniffed: Sniffed,
    pub decoder: DecoderId,
    /// Turns a panic of the decoder into `DecodeError::Crashed`.
    pub reader: Box<dyn ImageReader>,
}

/// Formats whose decoders work in another process: C code, unpackers, and code that is large or cannot
/// be stopped.
const ISOLATED: &[FormatId] = &[
    FormatId::Heic,
    FormatId::Avif,
    FormatId::WebP,
    FormatId::Jxl,
    FormatId::Tiff,
    FormatId::Exr,
    FormatId::Psd,
    FormatId::Svg,
    FormatId::Pdf,
    FormatId::Zip,
    FormatId::Rar,
    FormatId::SevenZip,
    FormatId::Tar,
];

/// The name of the decoder and its reader.
pub type Away = Result<(String, Box<dyn ImageReader>), DecodeError>;

/// Opens files in another process.
pub trait Isolation: Send + Sync {
    /// `None` leaves the file to this process.
    fn open(
        &self,
        src: &Arc<dyn ByteSource>,
        name_hint: Option<&str>,
        format: FormatId,
        ctx: &DecodeCtx,
    ) -> Option<Away>;
}

static ISOLATION: OnceLock<Box<dyn Isolation>> = OnceLock::new();

/// From now on [`open`] gives the formats with the largest risk to `with`. Counts once.
pub fn isolate(with: Box<dyn Isolation>) {
    let _ = ISOLATION.set(with);
}

/// Finds the format by content, with the file name as a hint, and reads the header.
pub fn open(
    src: &Arc<dyn ByteSource>,
    name_hint: Option<&str>,
    ctx: &DecodeCtx,
) -> Result<Opened, DecodeError> {
    let head = input::read_head(&**src, ctx)?;
    let sniffed = sniff(&head, name_hint);
    if ISOLATED.contains(&sniffed.format)
        && let Some(isolation) = ISOLATION.get()
        && let Some(opened) = isolation.open(src, name_hint, sniffed.format, ctx)
    {
        let (name, reader) = opened?;
        let known = decoders(sniffed.format).find(|decoder| decoder.id().0 == name);
        return Ok(Opened {
            sniffed,
            decoder: known.ok_or(DecodeError::Crashed)?.id(),
            reader,
        });
    }
    let mut error = DecodeError::unsupported(sniffed.format, "no decoder knows this format");
    for decoder in decoders(sniffed.format) {
        match catch(|| decoder.open(Arc::clone(src), ctx)) {
            Ok(reader) => {
                return Ok(Opened {
                    sniffed,
                    decoder: decoder.id(),
                    reader: Box::new(Guarded::new(reader)),
                });
            }
            Err(e @ DecodeError::Unsupported { .. }) => error = e,
            Err(e) => return Err(e),
        }
    }
    Err(error)
}

fn catch<T>(f: impl FnOnce() -> Result<T, DecodeError>) -> Result<T, DecodeError> {
    // Whatever the panic left half done is dropped by the callers and never used again.
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(Err(DecodeError::Crashed))
}

struct Guarded {
    info: ImageInfo,
    /// `None` after a panic.
    reader: Option<Box<dyn ImageReader>>,
}

impl Guarded {
    fn new(reader: Box<dyn ImageReader>) -> Self {
        Self {
            info: reader.info().clone(),
            reader: Some(reader),
        }
    }

    fn run<T>(
        &mut self,
        f: impl FnOnce(&mut dyn ImageReader) -> Result<T, DecodeError>,
    ) -> Result<T, DecodeError> {
        let mut reader = self.reader.take().ok_or(DecodeError::Crashed)?;
        let result = catch(|| {
            let result = f(&mut *reader);
            Ok((reader, result))
        });
        let (reader, result) = result?;
        self.reader = Some(reader);
        result
    }
}

impl ImageReader for Guarded {
    fn info(&self) -> &ImageInfo {
        &self.info
    }

    fn turn_to(&mut self, page: u32, ctx: &DecodeCtx) -> Result<(), DecodeError> {
        self.info = self.run(|reader| {
            reader.turn_to(page, ctx)?;
            Ok(reader.info().clone())
        })?;
        Ok(())
    }

    fn preview(&mut self, min_edge: u32, ctx: &DecodeCtx) -> Result<Option<Decoded>, DecodeError> {
        self.run(|reader| reader.preview(min_edge, ctx))
    }

    fn decode(&mut self, req: &DecodeReq, ctx: &DecodeCtx) -> Result<Decoded, DecodeError> {
        self.run(|reader| reader.decode(req, ctx))
    }

    fn frames(self: Box<Self>) -> Option<Box<dyn FrameReader>> {
        self.reader?.frames()
    }

    fn tiles(self: Box<Self>) -> Option<Box<dyn TileSource>> {
        self.reader?.tiles()
    }
}

#[cfg(test)]
mod tests {
    use fm_core::{Alpha, Cancel, ColorInfo, Limits, Orientation, Size};

    use super::*;

    struct Panics(ImageInfo);

    impl ImageReader for Panics {
        fn info(&self) -> &ImageInfo {
            &self.0
        }

        fn preview(&mut self, _: u32, _: &DecodeCtx) -> Result<Option<Decoded>, DecodeError> {
            Ok(None)
        }

        fn decode(&mut self, _: &DecodeReq, _: &DecodeCtx) -> Result<Decoded, DecodeError> {
            panic!("on purpose")
        }
    }

    #[test]
    fn a_panic_becomes_an_error() {
        let mut reader = Guarded::new(Box::new(Panics(ImageInfo {
            format: FormatId::Jpeg,
            size: Size::new(1, 1),
            orientation: Orientation::Normal,
            bits_per_channel: 8,
            alpha: Alpha::Opaque,
            color: ColorInfo::Srgb,
            color_assumed: true,
            pages: 1,
            frames: Some(1),
            has_gain_map: false,
        })));
        let (cancel, limits) = (Cancel::new(), Limits::for_open());
        let ctx = DecodeCtx::new(&cancel, &limits);
        assert!(matches!(reader.preview(1, &ctx), Ok(None)));
        let crashed = reader.decode(&DecodeReq::FULL, &ctx);
        assert!(matches!(crashed, Err(DecodeError::Crashed)));
        // The broken reader is not used again.
        let after = reader.preview(1, &ctx);
        assert!(matches!(after, Err(DecodeError::Crashed)));
    }
}
