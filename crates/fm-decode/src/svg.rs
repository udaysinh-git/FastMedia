//! SVG through `resvg`. It is drawn at the size that is asked for.

use std::sync::{Arc, LazyLock};

use fm_core::{
    Alpha, ByteSource, ColorInfo, DecodeCtx, DecodeError, DecodeReq, Decoded, Decoder, DecoderCaps,
    DecoderId, FormatId, ImageInfo, ImageReader, PixelFormat, Quality, Size, Target,
};
use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg::{FontdbResolver, ImageHrefResolver, Options, Resolvers, Tree};

use crate::buffer::rgba8;
use crate::input;
use crate::rows::{no_regions, still};

const FORMAT: FormatId = FormatId::Svg;
/// The full picture has at least this many pixels on its long side, so that an icon stays sharp
/// when it is enlarged.
const SHARP_EDGE: f32 = 3072.0;
const MAX_FILE: u64 = 64 << 20;

pub struct Svg;

impl Decoder for Svg {
    fn id(&self) -> DecoderId {
        DecoderId("resvg.svg")
    }

    fn formats(&self) -> &'static [FormatId] {
        &[FORMAT]
    }

    fn caps(&self) -> DecoderCaps {
        DecoderCaps::SCALED
    }

    fn open(
        &self,
        src: Arc<dyn ByteSource>,
        ctx: &DecodeCtx,
    ) -> Result<Box<dyn ImageReader>, DecodeError> {
        let mut limits = ctx.limits.clone();
        limits.max_input_bytes = limits.max_input_bytes.min(MAX_FILE);
        let limited = DecodeCtx {
            limits: &limits,
            ..*ctx
        };
        let bytes = input::read_whole(&*src, &limited)?;
        ctx.check()?;
        let resolvers = Resolvers {
            // A picture must not open other files of the user.
            image_href: ImageHrefResolver {
                resolve_string: Box::new(|_, _, _| None),
                ..ImageHrefResolver::default()
            },
            font: &*FONTS,
        };
        let tree = Tree::from_data(&bytes, &Options::default(), &resolvers);
        let tree = tree.map_err(|e| DecodeError::damaged(e.to_string()))?;
        let side = |side: f32| side.ceil().max(1.0) as u32;
        let size = Size::new(side(tree.size().width()), side(tree.size().height()));
        ctx.limits.check_side(size)?;
        let info = ImageInfo {
            color: ColorInfo::Srgb,
            color_assumed: false,
            ..still(FORMAT, size, Alpha::Straight)
        };
        Ok(Box::new(SvgReader { tree, info }))
    }
}

/// Finds the fonts of the system when the first text needs one.
static FONTS: LazyLock<FontdbResolver> = LazyLock::new(FontdbResolver::system);

struct SvgReader {
    tree: Tree,
    info: ImageInfo,
}

impl ImageReader for SvgReader {
    fn info(&self) -> &ImageInfo {
        &self.info
    }

    fn preview(&mut self, _: u32, _: &DecodeCtx) -> Result<Option<Decoded>, DecodeError> {
        Ok(None)
    }

    fn decode(&mut self, req: &DecodeReq, ctx: &DecodeCtx) -> Result<Decoded, DecodeError> {
        ctx.check()?;
        let (width, height) = (self.tree.size().width(), self.tree.size().height());
        let (scale, quality) = match req.target {
            Target::Region { .. } => return Err(no_regions(FORMAT)),
            Target::Full => ((SHARP_EDGE / width.max(height)).max(1.0), Quality::Full),
            Target::Fit {
                width: most_wide,
                height: most_high,
            } => {
                let scale = (most_wide as f32 / width).min(most_high as f32 / height);
                (scale, Quality::Fit)
            }
        };
        let side = |side: f32| (side * scale).round().max(1.0) as u32;
        let size = Size::new(side(width), side(height));
        ctx.limits.check_side(size)?;
        // The pixels of the crate and ours.
        let bytes = PixelFormat::Rgba8.bytes(size);
        ctx.limits.check_output(bytes.saturating_mul(2))?;
        input::probe(bytes)?;
        let picture = Pixmap::new(size.width, size.height);
        let mut picture = picture.ok_or_else(|| DecodeError::damaged("the size is wrong"))?;
        // Each side was rounded on its own.
        let fill = Transform::from_scale(size.width as f32 / width, size.height as f32 / height);
        resvg::render(&self.tree, fill, &mut picture.as_mut());
        ctx.check()?;
        let rows = picture.take_demultiplied();
        Ok(Decoded {
            base: Arc::new(rgba8(&self.info, size, &rows)?),
            gain_map: None,
            second_eye: None,
            orientation: self.info.orientation,
            full_size: self.info.full_size(),
            quality,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use fm_core::{Cancel, Limits};

    use super::*;

    #[test]
    fn a_packed_drawing_opens() {
        let drawing = br#"<svg xmlns="http://www.w3.org/2000/svg" width="30" height="20"/>"#;
        let mut packed = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        packed.write_all(drawing).unwrap();
        let source: Arc<dyn fm_core::ByteSource> =
            Arc::new(fm_core::MemorySource::new(packed.finish().unwrap()));
        let (cancel, limits) = (Cancel::new(), Limits::for_open());
        let ctx = DecodeCtx::new(&cancel, &limits);
        let opened = crate::open(&source, Some("a.svgz"), &ctx).unwrap();
        assert_eq!(opened.reader.info().size, Size::new(30, 20));
    }
}
