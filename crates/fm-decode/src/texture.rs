//! DDS and KTX2, the textures of games. Shows the first picture at full size, without the smaller
//! copies and the other sides of a cube.

use std::io::Read as _;
use std::sync::Arc;

use bytes::Bytes;
use fm_core::{
    Alpha, ByteSource, ColorInfo, DecodeCtx, DecodeError, DecodeReq, Decoded, Decoder, DecoderCaps,
    DecoderId, FormatId, ImageInfo, ImageReader, PixelBuf, PixelFormat, Size, Target,
};
use ruzstd::decoding::StreamingDecoder;

use crate::input::{self, u32_le};
use crate::linear::{from_half, to_half, zeroed};
use crate::rows::{cut_off, decode_whole, no_regions, part, still};

pub struct Dds;
pub struct Ktx2;

/// How the pixels are stored. The numbers are those of the BC formats.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Layout {
    Bc1,
    Bc2,
    Bc3,
    Bc4 {
        signed: bool,
    },
    Bc5 {
        signed: bool,
    },
    Bc6 {
        signed: bool,
    },
    Bc7,
    /// Whole bytes. Each number says which of them is red, green, blue and alpha.
    Bytes {
        size: usize,
        order: [Option<usize>; 4],
    },
    /// Up to four bytes with bit masks for red, green, blue and alpha.
    Masks {
        size: usize,
        masks: [u32; 4],
    },
    Half {
        channels: usize,
    },
    Float {
        channels: usize,
    },
}

const RGBA: [Option<usize>; 4] = [Some(0), Some(1), Some(2), Some(3)];
const BGRA: [Option<usize>; 4] = [Some(2), Some(1), Some(0), Some(3)];

impl Layout {
    fn block_bytes(self) -> Option<usize> {
        match self {
            Self::Bc1 | Self::Bc4 { .. } => Some(8),
            Self::Bc2 | Self::Bc3 | Self::Bc5 { .. } | Self::Bc6 { .. } | Self::Bc7 => Some(16),
            _ => None,
        }
    }

    fn pixel_bytes(self) -> usize {
        match self {
            Self::Bytes { size, .. } | Self::Masks { size, .. } => size,
            Self::Half { channels } => channels * 2,
            Self::Float { channels } => channels * 4,
            _ => 0,
        }
    }

    /// Bytes of a picture without gaps between its rows.
    fn bytes(self, size: Size) -> usize {
        let (width, height) = (size.width as usize, size.height as usize);
        match self.block_bytes() {
            Some(block) => width
                .div_ceil(4)
                .saturating_mul(height.div_ceil(4))
                .saturating_mul(block),
            None => width
                .saturating_mul(height)
                .saturating_mul(self.pixel_bytes()),
        }
    }

    fn is_float(self) -> bool {
        matches!(
            self,
            Self::Bc6 { .. } | Self::Half { .. } | Self::Float { .. }
        )
    }

    fn has_alpha(self) -> bool {
        match self {
            Self::Bc1 | Self::Bc2 | Self::Bc3 | Self::Bc7 => true,
            Self::Bc4 { .. } | Self::Bc5 { .. } | Self::Bc6 { .. } => false,
            Self::Bytes { order, .. } => order[3].is_some(),
            Self::Masks { masks, .. } => masks[3] != 0,
            Self::Half { channels } | Self::Float { channels } => channels == 4,
        }
    }
}

struct Texture {
    size: Size,
    layout: Layout,
    data: Bytes,
}

impl Decoder for Dds {
    fn id(&self) -> DecoderId {
        DecoderId("texture.dds")
    }

    fn formats(&self) -> &'static [FormatId] {
        &[FormatId::Dds]
    }

    fn caps(&self) -> DecoderCaps {
        DecoderCaps::empty()
    }

    fn open(
        &self,
        src: Arc<dyn ByteSource>,
        ctx: &DecodeCtx,
    ) -> Result<Box<dyn ImageReader>, DecodeError> {
        let bytes = input::read_whole(&*src, ctx)?;
        reader(FormatId::Dds, dds(&bytes)?, ctx)
    }
}

impl Decoder for Ktx2 {
    fn id(&self) -> DecoderId {
        DecoderId("texture.ktx2")
    }

    fn formats(&self) -> &'static [FormatId] {
        &[FormatId::Ktx2]
    }

    fn caps(&self) -> DecoderCaps {
        DecoderCaps::empty()
    }

    fn open(
        &self,
        src: Arc<dyn ByteSource>,
        ctx: &DecodeCtx,
    ) -> Result<Box<dyn ImageReader>, DecodeError> {
        let bytes = input::read_whole(&*src, ctx)?;
        reader(FormatId::Ktx2, ktx2(&bytes, ctx)?, ctx)
    }
}

fn reader(
    format: FormatId,
    texture: Texture,
    ctx: &DecodeCtx,
) -> Result<Box<dyn ImageReader>, DecodeError> {
    let size = texture.size;
    if size.is_empty() {
        return Err(DecodeError::damaged("the picture has no pixels"));
    }
    ctx.limits.check_side(size)?;
    let alpha = if texture.layout.has_alpha() {
        Alpha::Straight
    } else {
        Alpha::Opaque
    };
    let mut info = still(format, size, alpha);
    if texture.layout.is_float() {
        info.bits_per_channel = 16;
        info.color = ColorInfo::Cicp {
            primaries: 1,
            transfer: 8,
            matrix: 0,
            full_range: true,
        };
    }
    Ok(Box::new(TextureReader { info, texture }))
}

fn dds(bytes: &Bytes) -> Result<Texture, DecodeError> {
    const HAS_FOURCC: u32 = 4;
    let unsupported = |detail: String| DecodeError::unsupported(FormatId::Dds, detail);
    let word = |at: usize| u32_le(bytes, at).ok_or_else(cut_off);
    let size = Size::new(word(16)?, word(12)?);
    let mut start = 128;
    let layout = if word(80)? & HAS_FOURCC == 0 {
        let pixel = word(88)? as usize / 8;
        let masks = [word(92)?, word(96)?, word(100)?, word(104)?];
        if !(1..=4).contains(&pixel) {
            return Err(unsupported(format!("{pixel} bytes per pixel")));
        }
        Layout::Masks { size: pixel, masks }
    } else {
        let name = part(bytes, 84, 4)?;
        match name {
            b"DXT1" => Layout::Bc1,
            b"DXT2" | b"DXT3" => Layout::Bc2,
            b"DXT4" | b"DXT5" => Layout::Bc3,
            b"ATI1" | b"BC4U" => Layout::Bc4 { signed: false },
            b"BC4S" => Layout::Bc4 { signed: true },
            b"ATI2" | b"BC5U" => Layout::Bc5 { signed: false },
            b"BC5S" => Layout::Bc5 { signed: true },
            // Two numbers of Direct3D 9 for floats.
            [113, 0, 0, 0] => Layout::Half { channels: 4 },
            [116, 0, 0, 0] => Layout::Float { channels: 4 },
            b"DX10" => {
                start += 20;
                let format = word(128)?;
                dxgi(format).ok_or_else(|| unsupported(format!("format {format}")))?
            }
            _ => return Err(unsupported(format!("format {}", name.escape_ascii()))),
        }
    };
    let data = bytes.slice(bytes.len().min(start)..);
    Ok(Texture { size, layout, data })
}

/// The numbers of `DXGI_FORMAT`.
fn dxgi(format: u32) -> Option<Layout> {
    Some(match format {
        1 | 2 => Layout::Float { channels: 4 },
        5 | 6 => Layout::Float { channels: 3 },
        9 | 10 => Layout::Half { channels: 4 },
        27..=29 => Layout::Bytes {
            size: 4,
            order: RGBA,
        },
        60 | 61 => Layout::Bytes {
            size: 1,
            order: GRAY,
        },
        70..=72 => Layout::Bc1,
        73..=75 => Layout::Bc2,
        76..=78 => Layout::Bc3,
        79 | 80 => Layout::Bc4 { signed: false },
        81 => Layout::Bc4 { signed: true },
        82 | 83 => Layout::Bc5 { signed: false },
        84 => Layout::Bc5 { signed: true },
        87 | 90 | 91 => Layout::Bytes {
            size: 4,
            order: BGRA,
        },
        88 | 92 | 93 => Layout::Bytes {
            size: 4,
            order: BGRX,
        },
        94 | 95 => Layout::Bc6 { signed: false },
        96 => Layout::Bc6 { signed: true },
        97..=99 => Layout::Bc7,
        _ => return None,
    })
}

const BGRX: [Option<usize>; 4] = [Some(2), Some(1), Some(0), None];
const GRAY: [Option<usize>; 4] = [Some(0), Some(0), Some(0), None];

/// The numbers of `VkFormat`.
fn vulkan(format: u32) -> Option<Layout> {
    Some(match format {
        9 | 15 => Layout::Bytes {
            size: 1,
            order: GRAY,
        },
        23 | 29 => Layout::Bytes {
            size: 3,
            order: [Some(0), Some(1), Some(2), None],
        },
        30 | 36 => Layout::Bytes {
            size: 3,
            order: BGRX,
        },
        37 | 43 => Layout::Bytes {
            size: 4,
            order: RGBA,
        },
        44 | 50 => Layout::Bytes {
            size: 4,
            order: BGRA,
        },
        90 => Layout::Half { channels: 3 },
        97 => Layout::Half { channels: 4 },
        106 => Layout::Float { channels: 3 },
        109 => Layout::Float { channels: 4 },
        131..=134 => Layout::Bc1,
        135 | 136 => Layout::Bc2,
        137 | 138 => Layout::Bc3,
        139 => Layout::Bc4 { signed: false },
        140 => Layout::Bc4 { signed: true },
        141 => Layout::Bc5 { signed: false },
        142 => Layout::Bc5 { signed: true },
        143 => Layout::Bc6 { signed: false },
        144 => Layout::Bc6 { signed: true },
        145 | 146 => Layout::Bc7,
        _ => return None,
    })
}

fn ktx2(bytes: &Bytes, ctx: &DecodeCtx) -> Result<Texture, DecodeError> {
    let unsupported = |detail: String| DecodeError::unsupported(FormatId::Ktx2, detail);
    let word = |at: usize| u32_le(bytes, at).ok_or_else(cut_off);
    let place = |at: usize| -> Result<usize, DecodeError> {
        let (low, high) = (u64::from(word(at)?), u64::from(word(at + 4)?));
        usize::try_from(high << 32 | low).map_err(|_| cut_off())
    };
    let format = word(12)?;
    let layout = vulkan(format).ok_or_else(|| match format {
        0 => unsupported("Basis textures".into()),
        _ => unsupported(format!("format {format}")),
    })?;
    // A height of zero is a texture with one dimension.
    let size = Size::new(word(20)?, word(24)?.max(1));
    ctx.limits.check_side(size)?;
    // The first entry of the index is the picture at full size.
    let (start, len) = (place(80)?, place(88)?);
    let stored = part(bytes, start, len)?;
    let data = match word(44)? {
        0 => bytes.slice(start..start + len),
        2 => {
            let needed = layout.bytes(size);
            ctx.limits.check_output(needed as u64)?;
            let mut data = zeroed::<u8>(needed)?;
            let damaged = |e: String| DecodeError::damaged(format!("zstd: {e}"));
            let decoder = StreamingDecoder::new_with_max_window_size(stored, 128 << 20);
            let mut decoder = decoder.map_err(|e| damaged(e.to_string()))?;
            let read = decoder.read_exact(&mut data);
            read.map_err(|e| damaged(e.to_string()))?;
            data.into()
        }
        other => return Err(unsupported(format!("compression {other}"))),
    };
    Ok(Texture { size, layout, data })
}

struct TextureReader {
    info: ImageInfo,
    texture: Texture,
}

impl TextureReader {
    fn format(&self) -> PixelFormat {
        if self.texture.layout.is_float() {
            PixelFormat::Rgba16F
        } else {
            PixelFormat::Rgba8
        }
    }

    fn whole(&self, ctx: &DecodeCtx) -> Result<PixelBuf, DecodeError> {
        let Texture { size, layout, .. } = self.texture;
        let data = part(&self.texture.data, 0, layout.bytes(size))?;
        let mut pixels = PixelBuf::new(self.format(), size, self.info.alpha)?;
        pixels.color = self.info.color.clone();
        pixels.color_assumed = self.info.color_assumed;
        let stride = pixels.stride as usize;
        let width = size.width as usize;
        let texel = stride / width;
        if let Some(block) = layout.block_bytes() {
            let rows = data.chunks_exact(width.div_ceil(4) * block);
            for (rows, out) in rows.zip(pixels.bytes_mut().chunks_mut(stride * 4)) {
                ctx.check()?;
                for (x, block) in rows.chunks_exact(block).enumerate() {
                    let square = unpack(layout, block);
                    // The last blocks stick out of the picture.
                    let count = (width - x * 4).min(4) * texel;
                    let lines = out
                        .chunks_exact_mut(stride)
                        .zip(square.chunks_exact(4 * texel));
                    for (out, line) in lines {
                        out[x * 4 * texel..][..count].copy_from_slice(&line[..count]);
                    }
                }
            }
            return Ok(pixels);
        }
        let from = data.chunks_exact(layout.pixel_bytes());
        for (from, to) in from.zip(pixels.bytes_mut().chunks_exact_mut(texel)) {
            plain(layout, from, to);
        }
        Ok(pixels)
    }
}

/// A block of 4 x 4 pixels as RGBA with 8 bits, or with half floats for BC6.
fn unpack(layout: Layout, block: &[u8]) -> Vec<u8> {
    let mut out = vec![0; 64];
    match layout {
        Layout::Bc1 => bcdec_rs::bc1(block, &mut out, 16),
        Layout::Bc2 => bcdec_rs::bc2(block, &mut out, 16),
        Layout::Bc3 => bcdec_rs::bc3(block, &mut out, 16),
        Layout::Bc7 => bcdec_rs::bc7(block, &mut out, 16),
        Layout::Bc4 { signed } => {
            let mut gray = [0; 16];
            bcdec_rs::bc4(block, &mut gray, 4, signed);
            for (out, v) in out.as_chunks_mut().0.iter_mut().zip(gray) {
                *out = [v, v, v, 255];
            }
        }
        Layout::Bc5 { signed } => {
            let mut pairs = [0; 32];
            bcdec_rs::bc5(block, &mut pairs, 8, signed);
            for (out, [r, g]) in out.as_chunks_mut().0.iter_mut().zip(pairs.as_chunks().0) {
                *out = [*r, *g, 0, 255];
            }
        }
        _ => {
            let signed = layout == Layout::Bc6 { signed: true };
            let mut colors = [0_u16; 48];
            bcdec_rs::bc6h_half(block, &mut colors, 12, signed);
            out = vec![0; 128];
            let out = out.as_chunks_mut::<2>().0.as_chunks_mut().0;
            for (out, [r, g, b]) in out.iter_mut().zip(colors.as_chunks().0) {
                *out = [*r, *g, *b, to_half(1.0)].map(u16::to_ne_bytes);
            }
        }
    }
    out
}

fn plain(layout: Layout, from: &[u8], to: &mut [u8]) {
    match layout {
        Layout::Bytes { order, .. } => {
            for (to, from_at) in to.iter_mut().zip(order) {
                *to = from_at.map_or(255, |at| from[at]);
            }
        }
        Layout::Masks { masks, .. } => {
            let bits = (0..).zip(from).map(|(i, b)| u32::from(*b) << (8 * i));
            let bits: u32 = bits.sum();
            let mut color = masks.map(|mask| {
                if mask == 0 {
                    return None;
                }
                let most = u64::from(mask >> mask.trailing_zeros());
                let value = u64::from((bits & mask) >> mask.trailing_zeros());
                Some((value * 255 / most) as u8)
            });
            // One mask alone is a gray picture.
            if color[1].is_none() && color[2].is_none() {
                (color[1], color[2]) = (color[0], color[0]);
            }
            for (i, (to, value)) in to.iter_mut().zip(color).enumerate() {
                *to = value.unwrap_or(if i == 3 { 255 } else { 0 });
            }
        }
        _ => {
            let is_half = matches!(layout, Layout::Half { .. });
            let mut values = [0.0, 0.0, 0.0, 1.0];
            if is_half {
                for (value, bytes) in values.iter_mut().zip(from.as_chunks().0) {
                    *value = from_half(u16::from_le_bytes(*bytes));
                }
            } else {
                for (value, bytes) in values.iter_mut().zip(from.as_chunks().0) {
                    *value = f32::from_le_bytes(*bytes);
                }
            }
            for (to, value) in to.as_chunks_mut().0.iter_mut().zip(values) {
                *to = to_half(value).to_ne_bytes();
            }
        }
    }
}

impl ImageReader for TextureReader {
    fn info(&self) -> &ImageInfo {
        &self.info
    }

    fn preview(&mut self, _: u32, _: &DecodeCtx) -> Result<Option<Decoded>, DecodeError> {
        Ok(None)
    }

    fn decode(&mut self, req: &DecodeReq, ctx: &DecodeCtx) -> Result<Decoded, DecodeError> {
        ctx.check()?;
        if let Target::Region { .. } = req.target {
            return Err(no_regions(self.info.format));
        }
        ctx.limits
            .check_output(self.format().bytes(self.info.size))?;
        decode_whole(self.whole(ctx)?, &self.info, req.target, ctx)
    }
}
