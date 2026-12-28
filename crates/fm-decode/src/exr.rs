//! OpenEXR through the `exr` crate: the first layer with plain pixels.

use std::io::Cursor;
use std::sync::Arc;

use ::exr::meta::attribute::Chromaticities;
use ::exr::prelude::traits::*;
use ::exr::prelude::{FlatSamples, MetaData};
use bytes::Bytes;
use fm_core::{
    Alpha, ByteSource, ColorInfo, DecodeCtx, DecodeError, DecodeReq, Decoded, Decoder, DecoderCaps,
    DecoderId, FormatId, ImageInfo, ImageReader, PixelBuf, PixelFormat, Size, Target,
};

use crate::input::{self, Checked};
use crate::linear::to_half;
use crate::profile::{self, Primaries};
use crate::rows::{decode_whole, no_regions, still};

const FORMAT: FormatId = FormatId::Exr;

pub struct Exr;

impl Decoder for Exr {
    fn id(&self) -> DecoderId {
        DecoderId("exr.exr")
    }

    fn formats(&self) -> &'static [FormatId] {
        &[FORMAT]
    }

    fn caps(&self) -> DecoderCaps {
        DecoderCaps::HDR
    }

    fn open(
        &self,
        src: Arc<dyn ByteSource>,
        ctx: &DecodeCtx,
    ) -> Result<Box<dyn ImageReader>, DecodeError> {
        let bytes = input::read_whole(&*src, ctx)?;
        ctx.check()?;
        let meta = MetaData::read_from_buffered(Cursor::new(&bytes), false).map_err(map_error)?;
        let header = meta.headers.iter().find(|header| !header.deep);
        let header =
            header.ok_or_else(|| DecodeError::unsupported(FORMAT, "a file with deep data only"))?;
        let side = |side: usize| u32::try_from(side).unwrap_or(u32::MAX);
        let size = Size::new(side(header.layer_size.x()), side(header.layer_size.y()));
        if size.is_empty() {
            return Err(DecodeError::damaged("the picture has no pixels"));
        }
        ctx.limits.check_side(size)?;
        let names = header.channels.list.iter().map(|c| c.name.to_string());
        let names: Vec<String> = names.collect();
        let picks = Picks::new(&names)
            .ok_or_else(|| DecodeError::unsupported(FORMAT, "no channels with colours"))?;
        let samples: u64 = { header.channels.list.iter() }
            .map(|channel| size.pixels() * channel.sample_type.bytes_per_sample() as u64)
            .sum();
        let alpha = if picks.alpha.is_some() {
            Alpha::Straight
        } else {
            Alpha::Opaque
        };
        let own = header.shared_attributes.chromaticities.and_then(color);
        let info = ImageInfo {
            bits_per_channel: 16,
            color: own.unwrap_or(ColorInfo::Cicp {
                primaries: 1,
                transfer: 8,
                matrix: 0,
                full_range: true,
            }),
            color_assumed: false,
            ..still(FORMAT, size, alpha)
        };
        Ok(Box::new(ExrReader {
            bytes,
            info,
            picks,
            samples,
        }))
    }
}

/// The colours of a file that names them. BT.709 needs nothing special.
fn color(found: Chromaticities) -> Option<ColorInfo> {
    let point = |v: ::exr::math::Vec2<f32>| [f64::from(v.x()), f64::from(v.y())];
    let primaries = Primaries {
        white: point(found.white),
        red: point(found.red),
        green: point(found.green),
        blue: point(found.blue),
    };
    let near =
        |a: [f64; 2], b: [f64; 2]| (a[0] - b[0]).abs() < 0.002 && (a[1] - b[1]).abs() < 0.002;
    let is_srgb = near(primaries.red, [0.64, 0.33]) && near(primaries.green, [0.30, 0.60]);
    if is_srgb {
        return None;
    }
    profile::from_png(Some(1.0), Some(primaries))
}

/// Which channels make the picture.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Picks {
    color: [usize; 3],
    alpha: Option<usize>,
}

impl Picks {
    fn new(names: &[String]) -> Option<Self> {
        // Plain names first, then those of a layer inside the name, like "diffuse.R".
        let find = |name: &str| {
            let is_plain = |found: &&String| found.eq_ignore_ascii_case(name);
            let is_layer = |found: &&String| {
                let last = found.rsplit_once('.').map(|(_, last)| last);
                last.is_some_and(|last| last.eq_ignore_ascii_case(name))
            };
            let at = |found: &String| names.iter().position(|name| name == found);
            let plain = names.iter().find(is_plain).and_then(at);
            plain.or_else(|| names.iter().find(is_layer).and_then(at))
        };
        let color = match (find("R"), find("G"), find("B")) {
            (Some(r), Some(g), Some(b)) => [r, g, b],
            // Gray, and depth or masks, whose only channel can have any name.
            _ => [find("Y").or((!names.is_empty()).then_some(0))?; 3],
        };
        let alpha = find("A").filter(|alpha| !color.contains(alpha));
        Some(Self { color, alpha })
    }
}

struct ExrReader {
    bytes: Bytes,
    info: ImageInfo,
    picks: Picks,
    /// Memory that the crate needs for all channels.
    samples: u64,
}

impl ExrReader {
    fn whole(&self, ctx: &DecodeCtx) -> Result<PixelBuf, DecodeError> {
        let size = self.info.size;
        let image = read()
            .no_deep_data()
            .largest_resolution_level()
            .all_channels()
            .first_valid_layer()
            .all_attributes()
            .from_buffered(Checked::new(&self.bytes, ctx));
        // The error of the crate may only say that it was stopped.
        ctx.check()?;
        let image = image.map_err(map_error)?;
        let layer = image.layer_data;
        let count = size.pixels() as usize;
        let channel = |index: usize| {
            let channel = layer.channel_data.list.get(index);
            // Reduced colour channels go with brightness, which is enough for a gray picture.
            channel.filter(|channel| channel.sample_data.len() == count)
        };
        let [r, g, b] = self.picks.color.map(channel);
        let (Some(r), Some(g), Some(b)) = (r, g, b) else {
            return Err(DecodeError::unsupported(FORMAT, "reduced channels"));
        };
        let alpha = self.picks.alpha.and_then(channel);
        let mut pixels = PixelBuf::new(PixelFormat::Rgba16F, size, self.info.alpha)?;
        pixels.color = self.info.color.clone();
        pixels.color_assumed = self.info.color_assumed;
        let out = pixels.bytes_mut().as_chunks_mut::<2>().0;
        for (i, out) in out.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let a = alpha.map_or(1.0, |alpha| sample(&alpha.sample_data, i));
            // Colours are stored multiplied by alpha. Light without cover has none to divide by.
            let undo = if a > 0.0 && a < 1.0 { 1.0 / a } else { 1.0 };
            let color = [r, g, b].map(|c| sample(&c.sample_data, i) * undo);
            *out = [color[0], color[1], color[2], a].map(|v| to_half(v).to_ne_bytes());
        }
        Ok(pixels)
    }
}

fn sample(samples: &FlatSamples, at: usize) -> f32 {
    let value = match samples {
        FlatSamples::F16(values) => values[at].to_f32(),
        FlatSamples::F32(values) => values[at],
        FlatSamples::U32(values) => values[at] as f32,
    };
    if value.is_finite() { value } else { 0.0 }
}

impl ImageReader for ExrReader {
    fn info(&self) -> &ImageInfo {
        &self.info
    }

    fn preview(&mut self, _: u32, _: &DecodeCtx) -> Result<Option<Decoded>, DecodeError> {
        Ok(None)
    }

    fn decode(&mut self, req: &DecodeReq, ctx: &DecodeCtx) -> Result<Decoded, DecodeError> {
        ctx.check()?;
        if let Target::Region { .. } = req.target {
            return Err(no_regions(FORMAT));
        }
        let bytes = PixelFormat::Rgba16F.bytes(self.info.size) + self.samples;
        ctx.limits.check_output(bytes)?;
        input::probe(bytes)?;
        decode_whole(self.whole(ctx)?, &self.info, req.target, ctx)
    }
}

fn map_error(error: ::exr::error::Error) -> DecodeError {
    use ::exr::error::Error;
    match error {
        Error::NotSupported(what) => DecodeError::unsupported(FORMAT, what),
        Error::Io(error) => error.into(),
        other => DecodeError::damaged(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use fm_core::{Cancel, Limits};
    use fm_testkit::corpus_bytes;

    use super::*;

    #[test]
    fn the_crate_stops_in_the_middle_of_a_file() {
        let (cancel, limits) = (Cancel::new(), Limits::for_open());
        let bytes = Bytes::from(corpus_bytes("small.exr"));
        let mut file = Checked::new(&bytes, &DecodeCtx::new(&cancel, &limits));
        assert!(MetaData::read_from_buffered(&mut file, false).is_ok());
        cancel.cancel();
        let read = read().no_deep_data().largest_resolution_level();
        let read = read.all_channels().first_valid_layer().all_attributes();
        assert!(read.from_buffered(file).is_err());
    }
}
