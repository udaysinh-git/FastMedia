//! Shared types, traits, errors and cancellation used by every other crate.
//!
//! This crate has no I/O and no decoders, so every other crate can depend on it cheaply.

mod anim;
mod cancel;
mod cause;
mod decode;
mod demand;
mod error;
mod format;
mod geometry;
mod id;
mod immersive;
mod pixel;
mod snapshot;
mod sniff;
mod source;
mod startup;
mod timeline;
pub mod trace;
pub mod tune;
mod upload;
mod volume;

pub use anim::{FrameStream, NextFrame, ReadyFrame};
pub use cancel::{Cancel, OnCancel};
pub use cause::Cause;
pub use decode::{
    AnimInfo, Checkpoint, DecodeCtx, DecodeReq, Decoder, DecoderCaps, DecoderId, Frame,
    FrameReader, ImageInfo, ImageReader, Limits, PartialImage, Target, TileCost, TileGeometry,
    TileSource,
};
pub use demand::{
    Demand, DemandMode, Direction, FirstScreen, FocusItem, FocusNeed, Nav, ThumbBucket, ViewId,
    VisibleRange,
};
pub use error::{
    BoxError, Certificate, Challenge, Codec, DecodeError, Retry, Trust, VfsError, VfsErrorKind,
};
pub use format::{FormatId, MediaKind, is_shared_name};
pub use geometry::{Orientation, Rect, Size};
pub use id::{ItemId, Location, MemberPath, PlaceId, SetId, SourceKey, VPath, Version};
pub use immersive::{Area, Immersive, Packing, Projection};
pub use pixel::{
    AllocError, Alpha, ColorInfo, Decoded, GainMap, GainMapParams, PixelBuf, PixelFormat,
    PixelStorage, Quality,
};
pub use snapshot::{
    EntryFlags, GridSource, ItemDetails, ListState, Row, SetSnapshot, Sort, SortKey, StoreView,
};
pub use sniff::{SNIFF_LEN, SniffBasis, Sniffed, sniff};
pub use source::{ByteSource, MemorySource, Seekable};
pub use startup::{StartupGuard, Subsystem};
pub use timeline::{Mark, Timeline};
pub use upload::{
    GpuLimits, SurfaceKey, SurfaceStage, TextureAlpha, TextureClass, TextureDesc, UploadError,
    UploadFormat, UploadLease, Uploader,
};
pub use volume::{Volume, set_volumes};

/// Pixels a tile repeats from its neighbours on each side.
pub const TILE_BORDER: u32 = 4;
