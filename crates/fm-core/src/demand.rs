//! What the interface wants to see. The interface builds a [`Demand`], the engine answers it.

use std::ops::Range;

use smallvec::SmallVec;

use crate::{ItemId, Rect, SetId, Size};

/// One viewer or browser that sends demands, normally one per window. The shell gives out the
/// numbers and never uses one twice in a session.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub struct ViewId(pub u32);

/// Everything one view needs at this moment.
///
/// It is a complete statement and replaces the previous demand of the same [`ViewId`]: work that
/// only the old one asked for is cancelled. The interface thread builds it after a change of focus,
/// canvas size, visible range or mode, and compares it with the last one before it sends it.
#[derive(Clone, Debug, PartialEq)]
pub struct Demand {
    /// Rises with every demand of the view. The engine ignores one that is older than the last.
    pub rev: u64,
    pub mode: DemandMode,
    /// The items on screen, the most important one first. More than one only in compare mode.
    /// A pointer press on a cell also puts that item here, before the click is complete.
    pub focus: SmallVec<[FocusItem; 4]>,
    /// Area for one item in physical pixels. In compare mode this is one pane.
    pub canvas: Size,
    pub nav: Nav,
    /// What the grid and the filmstrip show.
    pub visible: SmallVec<[VisibleRange; 2]>,
    /// Video or audio is playing. The engine then prefetches nothing from the place it comes from.
    pub media_playing: bool,
}

/// Selects the order of the lanes in the scheduler, 01 section 4.6.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub enum DemandMode {
    #[default]
    Viewer,
    Browser,
    Compare,
    Slideshow,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct FocusItem {
    pub item: ItemId,
    /// Counts from 0.
    pub page: u32,
    pub need: FocusNeed,
}

/// How many pixels the view can use now. The engine goes on to the full picture by itself after
/// 250 ms at rest, so the interface asks for `Full` only when the zoom needs it.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum FocusNeed {
    /// Enough for [`Demand::canvas`].
    Fit,
    Full,
    Tiles {
        /// In pixels of `level`, in stored orientation.
        rect: Rect,
        /// 0 is the full size, each next level is half as large.
        level: u8,
    },
}

/// How the user moves through the set, measured by the interface over the last four moves.
/// The engine finds out itself when the user has settled: 80 ms after the last new focus.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct Nav {
    pub direction: Direction,
    /// 0 at rest.
    pub items_per_second: f32,
    /// The key is down and repeats. No full decode starts while this is set.
    pub held: bool,
}

#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub enum Direction {
    #[default]
    Forward,
    Backward,
}

/// Cells on screen in the display order of the snapshot with revision `set_rev`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VisibleRange {
    pub set: SetId,
    pub set_rev: u64,
    /// Display positions, see [`crate::GridSource::item_at`].
    pub items: Range<usize>,
    pub bucket: ThumbBucket,
}

/// The cells that a grid is going to show once a folder is open. It goes with the command that
/// opens the folder, so their thumbnails do not wait for the first frame.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FirstScreen {
    /// Display positions. They may lie beyond the end of the folder.
    pub items: Range<usize>,
    pub bucket: ThumbBucket,
}

/// Long edge of a thumbnail texture. The store keeps the same sizes, so nothing is resized between
/// the disk and the GPU.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum ThumbBucket {
    Px160,
    Px320,
    Px640,
}

impl ThumbBucket {
    /// In physical pixels.
    pub const fn edge(self) -> u32 {
        match self {
            Self::Px160 => 160,
            Self::Px320 => 320,
            Self::Px640 => 640,
        }
    }
}
