//! The end of a flight in the grid.

use fm_core::{ItemId, Orientation};
use fm_engine::{Engine, ThumbState};
use fm_gpu::{Rect, TexturePool};
use fm_scene::SurfaceStore as _;

use super::{bucket, cell_rect, physical};
use crate::state::WindowState;
use crate::transition::{Piece, Thumb};

/// The place of the picture in its cell when at least a part of it is on screen, and the texture
/// that the grid draws there.
pub(crate) fn cell(
    window: &WindowState,
    engine: &Engine,
    textures: &TexturePool,
    item: ItemId,
    scale: f32,
) -> (Option<Rect>, Thumb) {
    let area = window.browser.area.map(|area| physical(area, scale));
    let rect = cell_rect(window, engine, item, scale);
    let rect = rect
        .zip(area)
        .filter(|(rect, area)| rect.y < area.y + area.height && rect.y + rect.height > area.y);
    let edge = window.browser.edge() * scale;
    let thumb = match engine.thumb(item, bucket(edge)) {
        ThumbState::Ready(key) => match textures.frame(&key) {
            Some(frame) => Thumb::Ready(Piece {
                id: frame.revision,
                frame,
                orient: Orientation::Normal,
            }),
            None => Thumb::Pending,
        },
        ThumbState::Pending => Thumb::Pending,
        ThumbState::Failed => Thumb::Missing,
    };
    (rect.map(|(rect, _)| rect), thumb)
}

/// Texels along the longer side of a thumbnail that was made smaller.
pub(crate) fn edge(window: &WindowState, scale: f32) -> u32 {
    bucket(window.browser.edge() * scale).edge()
}

/// A cell that was never on screen does not know the shape of its picture. The viewer does, which
/// shows it at `place`.
pub(crate) fn set_shape(
    window: &mut WindowState,
    engine: &Engine,
    item: ItemId,
    place: Rect,
    scale: f32,
) {
    let size = engine.view(item).full_size;
    let size = size.map_or([place.width, place.height], |size| {
        [size.width, size.height].map(|side| side as f32)
    });
    let shape = size.map(|side| side / scale);
    window.browser.shapes.entry(item).or_insert(shape);
}
