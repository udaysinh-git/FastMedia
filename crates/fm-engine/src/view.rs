use std::sync::Arc;

use fm_core::{DecodeError, Decoded, FormatId, Orientation, Quality, Size, SurfaceKey};

/// The best that is there for one item at this moment. All fields are empty for an unknown item.
///
/// It holds no GPU memory. `fm_scene::SurfaceStore::frame` turns `surface` into a frame, and that
/// frame keeps its texture alive for as long as somebody holds it.
#[derive(Clone, Debug, Default)]
pub struct ItemView {
    /// The best texture that has been handed to the renderer.
    pub surface: Option<SurfaceKey>,
    /// Quality of `surface`.
    pub quality: Option<Quality>,
    /// The pixels in main memory, with the values of the file. For the colour picker and the hex
    /// view. Can be gone while `surface` is still there.
    pub pixels: Option<Decoded>,
    /// To be applied when `surface` is drawn. `Normal` for thumbnails.
    pub orientation: Orientation,
    /// Displayed size of the file at full resolution, known from the header on.
    pub full_size: Option<Size>,
    /// By content. Until the file has been read only the kind by name is known, see `Row::kind`.
    pub format: Option<FormatId>,
    /// There may be more than one frame, see [`crate::Engine::animate`].
    pub is_animated: bool,
    /// More than 1 for comic archives and documents. Known from the header on.
    pub pages: Option<u32>,
    /// 0 to 1 while a remote file arrives.
    pub progress: Option<f32>,
    /// Why there will be nothing better.
    pub error: Option<Arc<DecodeError>>,
}

/// What the store remembers of a thumbnail that is still on its way.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct ThumbHint {
    /// In texels, up to one of them on each side.
    pub size: Size,
    /// A tiny picture to be stretched over the cell. The renderer may not have it yet.
    pub tiny: Option<SurfaceKey>,
}

/// What the work on a thumbnail has found out about the file itself.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct ThumbFacts {
    /// In pixels, as displayed.
    pub full_size: Option<Size>,
    /// Why there is no thumbnail, when the file is to blame.
    pub trouble: Option<FileTrouble>,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum FileTrouble {
    Damaged,
    Unsupported,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum ThumbState {
    /// Not there yet. The grid draws the plate of the kind.
    Pending,
    /// See [`ItemView`] about the lifetime of the texture.
    Ready(SurfaceKey),
    /// There is no thumbnail and none will come.
    Failed,
}
