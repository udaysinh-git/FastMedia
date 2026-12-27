//! Shared types, traits, errors and cancellation used by every other crate.
//!
//! This crate has no I/O and no decoders, so every other crate can depend on it cheaply.

mod cancel;
mod decode;
mod error;
mod format;
mod geometry;
mod id;
mod pixel;
mod sniff;
mod source;
mod timeline;

pub use cancel::Cancel;
pub use decode::{
    AnimInfo, Checkpoint, DecodeCtx, DecodeReq, Decoder, DecoderCaps, DecoderId, Frame,
    FrameReader, ImageInfo, ImageReader, Limits, PartialImage, Target, TileCost, TileGeometry,
    TileSource,
};
pub use error::{BoxError, Codec, DecodeError, Retry, VfsError, VfsErrorKind};
pub use format::{FormatId, MediaKind};
pub use geometry::{Orientation, Rect, Size};
pub use id::{ItemId, Location, MemberPath, PlaceId, SetId, SourceKey, VPath, Version};
pub use pixel::{
    AllocError, Alpha, ColorInfo, Decoded, GainMap, GainMapParams, PixelBuf, PixelFormat,
    PixelStorage, Quality,
};
pub use sniff::{SNIFF_LEN, SniffBasis, Sniffed, sniff};
pub use source::{ByteSource, MemorySource, Seekable};
pub use timeline::{Mark, Timeline};

/// Pixels a tile repeats from its neighbours on each side.
pub const TILE_BORDER: u32 = 4;
