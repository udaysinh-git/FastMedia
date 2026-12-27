use fm_core::Orientation;
use fm_gpu::Rect;

use crate::SurfaceFrame;

/// One draw of a picture, for the canvas, a flight, a compare pane or an album cover.
/// Plain data: the interface builds it anew for each frame.
#[derive(Clone)]
pub struct MediaQuad {
    pub frame: SurfaceFrame,
    /// Cross fade target and amount from 0 to 1. Both pictures fill `dst`.
    pub next: Option<(SurfaceFrame, f32)>,
    /// Physical pixels of the window, may be fractional.
    pub dst: Rect,
    /// Part of the upright picture to show, 0 to 1.
    pub src: Rect,
    /// Turns the stored picture upright.
    pub orient: Orientation,
    pub clip: RoundedClip,
    /// 0 to 1.
    pub opacity: f32,
    pub adjust: AdjustId,
    pub filter: Filter,
}

impl MediaQuad {
    /// The whole picture in `dst`, without a crop, fade or rounded corner.
    pub fn new(frame: SurfaceFrame, dst: Rect) -> Self {
        Self {
            frame,
            next: None,
            dst,
            src: Rect::UNIT,
            orient: Orientation::Normal,
            clip: RoundedClip {
                rect: dst,
                radius: 0.0,
            },
            opacity: 1.0,
            adjust: AdjustId::NEUTRAL,
            filter: Filter::Smooth,
        }
    }
}

/// Physical pixels of the window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RoundedClip {
    pub rect: Rect,
    pub radius: f32,
}

/// Names a block of exposure and similar values, 02 section 5.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
pub struct AdjustId(pub u32);

impl AdjustId {
    /// Changes nothing.
    pub const NEUTRAL: Self = Self(0);
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Filter {
    /// One texel per physical pixel, for a texture of the exact size.
    Exact,
    /// Mips below 100%, Catmull-Rom above. Right for everything that moves.
    #[default]
    Smooth,
    /// Square pixels with one physical pixel of blending at their edges.
    Nearest,
    /// The Lanczos version for a picture at rest below 100%.
    Rest,
}
