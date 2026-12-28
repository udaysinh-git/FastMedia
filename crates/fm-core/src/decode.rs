use std::any::Any;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::{
    Alpha, ByteSource, Cancel, ColorInfo, DecodeError, Decoded, FormatId, Orientation, PixelBuf,
    Rect, Size,
};

/// Name of a decoder such as `jpeg.zune`. It becomes part of where a thumbnail came from.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub struct DecoderId(pub &'static str);

bitflags::bitflags! {
    #[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
    pub struct DecoderCaps: u16 {
        /// Can decode at a reduced size for less work.
        const SCALED = 1 << 0;
        /// Can return a preview stored in the file.
        const PREVIEW = 1 << 1;
        const REGION = 1 << 2;
        const TILES = 1 << 3;
        const FRAMES = 1 << 4;
        const PAGES = 1 << 5;
        const HDR = 1 << 6;
        /// Has to run in the worker process.
        const ISOLATE = 1 << 7;
    }
}

pub trait Decoder: Send + Sync {
    fn id(&self) -> DecoderId;
    fn formats(&self) -> &'static [FormatId];
    fn caps(&self) -> DecoderCaps;
    /// Reads the header. `DecodeError::Unsupported` lets the next decoder try.
    fn open(
        &self,
        src: Arc<dyn ByteSource>,
        ctx: &DecodeCtx,
    ) -> Result<Box<dyn ImageReader>, DecodeError>;
}

pub trait ImageReader: Send {
    fn info(&self) -> &ImageInfo;
    /// Goes to a page, counted from 0. `info` tells its size from then on.
    fn turn_to(&mut self, page: u32, _ctx: &DecodeCtx) -> Result<(), DecodeError> {
        if page == 0 {
            return Ok(());
        }
        Err(DecodeError::damaged("the file has no such page"))
    }
    /// Best stored preview with a long edge of at least `min_edge`, or the largest there is.
    fn preview(&mut self, min_edge: u32, ctx: &DecodeCtx) -> Result<Option<Decoded>, DecodeError>;
    fn decode(&mut self, req: &DecodeReq, ctx: &DecodeCtx) -> Result<Decoded, DecodeError>;
    fn frames(self: Box<Self>) -> Option<Box<dyn FrameReader>> {
        None
    }
    fn tiles(self: Box<Self>) -> Option<Box<dyn TileSource>> {
        None
    }
}

/// What the header says about a picture.
#[derive(Clone, Debug)]
pub struct ImageInfo {
    pub format: FormatId,
    /// Stored size, before `orientation`.
    pub size: Size,
    pub orientation: Orientation,
    pub bits_per_channel: u8,
    pub alpha: Alpha,
    pub color: ColorInfo,
    pub color_assumed: bool,
    pub pages: u32,
    /// 1 for a still picture, `None` when counting would need the whole file.
    pub frames: Option<u32>,
    pub has_gain_map: bool,
}

impl ImageInfo {
    /// The size after `orientation`.
    pub fn full_size(&self) -> Size {
        self.orientation.apply(self.size)
    }
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct DecodeReq {
    pub page: u32,
    pub target: Target,
}

impl DecodeReq {
    pub const FULL: Self = Self {
        page: 0,
        target: Target::Full,
    };

    pub const fn fit(size: Size) -> Self {
        Self {
            page: 0,
            target: Target::Fit {
                width: size.width,
                height: size.height,
            },
        }
    }
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Target {
    /// The area the picture will be fitted into, in displayed orientation. The result is at
    /// least as large as the fitted picture, and never larger than the file.
    Fit {
        width: u32,
        height: u32,
    },
    Full,
    Region {
        rect: Rect,
        level: u8,
    },
}

/// A state of a picture that is still arriving.
#[derive(Clone, Debug)]
pub struct PartialImage {
    pub image: Decoded,
    /// Finished passes over the picture.
    pub scans: u32,
}

#[derive(Copy, Clone)]
pub struct DecodeCtx<'a> {
    pub cancel: &'a Cancel,
    pub limits: &'a Limits,
    pub progress: &'a dyn Fn(PartialImage),
}

impl<'a> DecodeCtx<'a> {
    /// A context that ignores progress.
    pub fn new(cancel: &'a Cancel, limits: &'a Limits) -> Self {
        fn ignore(_: PartialImage) {}
        Self {
            cancel,
            limits,
            progress: &ignore,
        }
    }

    /// Decoders call this at least once per band of rows.
    pub fn check(&self) -> Result<(), DecodeError> {
        if self.cancel.is_cancelled() {
            Err(DecodeError::Cancelled)
        } else if Instant::now() >= self.limits.deadline {
            Err(DecodeError::TimedOut)
        } else {
            Ok(())
        }
    }
}

#[derive(Clone, Debug)]
pub struct Limits {
    pub max_side: u32,
    /// Also holds for working memory that grows with the picture.
    pub max_output_bytes: u64,
    pub max_input_bytes: u64,
    pub max_frames: u32,
    pub deadline: Instant,
    /// Nobody needs more pixels than the target has, so a decoder may give half of its sides, or
    /// reduce the picture while it reads.
    pub thumbnail: bool,
}

impl Limits {
    /// For a file the user opened. The caller lowers `max_output_bytes` to a quarter of the
    /// free memory when that is less.
    pub fn for_open() -> Self {
        Self {
            max_side: 1_000_000,
            max_output_bytes: 512 << 20,
            max_input_bytes: 1 << 30,
            max_frames: 100_000,
            deadline: Instant::now() + crate::tune::DECODE_SECONDS.seconds(),
            thumbnail: false,
        }
    }

    /// As much memory as for an open file, since some decoders need the whole picture. What runs at
    /// the same time is limited by the engine.
    pub fn for_thumbnail() -> Self {
        Self {
            deadline: Instant::now() + Duration::from_secs(5),
            thumbnail: true,
            ..Self::for_open()
        }
    }

    pub fn check_side(&self, size: Size) -> Result<(), DecodeError> {
        let side = size.long_edge();
        if side > self.max_side {
            return Err(DecodeError::TooWide {
                side,
                allowed: self.max_side,
            });
        }
        Ok(())
    }

    pub fn check_output(&self, needed: u64) -> Result<(), DecodeError> {
        Self::check_bytes(needed, self.max_output_bytes)
    }

    pub fn check_input(&self, needed: u64) -> Result<(), DecodeError> {
        Self::check_bytes(needed, self.max_input_bytes)
    }

    fn check_bytes(needed: u64, allowed: u64) -> Result<(), DecodeError> {
        if needed > allowed {
            return Err(DecodeError::TooLarge { needed, allowed });
        }
        Ok(())
    }
}

pub trait FrameReader: Send {
    fn info(&self) -> &AnimInfo;
    /// The next fully composed frame, with disposal applied.
    fn next(&mut self, ctx: &DecodeCtx) -> Result<Option<Frame>, DecodeError>;
    fn rewind(&mut self) -> Result<(), DecodeError>;
    fn checkpoint(&self) -> Option<Checkpoint>;
    fn restore(&mut self, checkpoint: &Checkpoint) -> Result<(), DecodeError>;
}

#[derive(Clone, Debug)]
pub struct AnimInfo {
    pub size: Size,
    /// How often all frames are shown. `None` repeats for ever.
    pub loops: Option<u32>,
    pub frames: Option<u32>,
}

#[derive(Clone, Debug)]
pub struct Frame {
    pub index: u32,
    pub start: Duration,
    pub delay: Duration,
    pub pixels: Arc<PixelBuf>,
}

/// State of a `FrameReader` before frame `index`. Only the reader that made it can use it.
#[derive(Clone)]
pub struct Checkpoint {
    pub index: u32,
    pub start: Duration,
    pub state: Arc<dyn Any + Send + Sync>,
}

pub trait TileSource: Send + Sync {
    fn geometry(&self) -> TileGeometry;
    fn cost(&self) -> TileCost;
    fn read_tile(
        &self,
        level: u8,
        x: u32,
        y: u32,
        ctx: &DecodeCtx,
    ) -> Result<PixelBuf, DecodeError>;
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct TileGeometry {
    pub size: Size,
    pub levels: u8,
    pub tile: u32,
    /// Pixels repeated from the neighbours, see [`crate::TILE_BORDER`].
    pub border: u32,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum TileCost {
    /// Every tile costs about the same.
    Random,
    /// A tile costs as much as everything before it.
    Sequential,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_reports_cancel_before_deadline() {
        let cancel = Cancel::new();
        let mut limits = Limits::for_open();
        assert!(DecodeCtx::new(&cancel, &limits).check().is_ok());
        limits.deadline = Instant::now();
        let late = DecodeCtx::new(&cancel, &limits).check();
        assert!(matches!(late, Err(DecodeError::TimedOut)));
        cancel.cancel();
        let stopped = DecodeCtx::new(&cancel, &limits).check();
        assert!(matches!(stopped, Err(DecodeError::Cancelled)));
    }

    #[test]
    fn limits_allow_the_exact_size() {
        let limits = Limits::for_thumbnail();
        assert!(limits.check_output(limits.max_output_bytes).is_ok());
        let error = limits.check_output(limits.max_output_bytes + 1);
        assert!(matches!(error, Err(DecodeError::TooLarge { .. })));
        assert!(limits.check_side(Size::new(1_000_000, 1)).is_ok());
        let error = limits.check_side(Size::new(1, 1_000_001)).unwrap_err();
        assert_eq!(
            error.to_string(),
            "a side of 1000001 pixels, 1000000 are allowed"
        );
    }
}
