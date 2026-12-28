//! The end of a flight in the viewer.

use fm_canvas::ViewTransform;
use fm_core::{GridSource as _, ItemId, MediaKind, Orientation, Size, SurfaceStage};
use fm_engine::Engine;
use fm_gpu::{Rect, TexturePool};
use fm_scene::SurfaceStore as _;

use super::{ViewerState, fit_view};
use crate::state::WindowState;
use crate::transition::Piece;

/// Films change their pixels all the time and stay the same picture.
const FILM: u64 = u64::MAX;

/// Where the viewer shows the item at rest, on whole pixels as the canvas puts it there. `None`
/// while nothing is known about its size.
pub(crate) fn place(
    window: &WindowState,
    engine: &Engine,
    item: ItemId,
    viewport: Rect,
) -> Option<Rect> {
    let viewer = &window.viewer;
    let stage = viewer.stage.borrow();
    if viewer.shown == Some(item) {
        let (view, size) = (stage.camera.view(), stage.camera.picture());
        let is_film = viewer
            .view
            .as_ref()
            .is_some_and(|view| is_film(view.kind()));
        return Some(if is_film {
            rounded(&view, size)
        } else {
            rested(&view, size)
        });
    }
    let view = engine.view(item);
    let set = window.set.and_then(|set| engine.snapshot(set));
    let details = set.and_then(|set| set.details(item));
    let known = view.full_size;
    let known = known.or_else(|| details.and_then(|details| details.dimensions));
    let guess = viewer.guess.filter(|(guessed, _)| *guessed == item);
    let size = known.or(guess.map(|(_, size)| size))?;
    let size = own_turn(viewer, engine, item)
        .unwrap_or_default()
        .apply(size);
    Some(rested(&fit_view(stage.camera.fit(), size, viewport), size))
}

/// The same numbers as in `fm_canvas`, so the last frame of a flight and the first one after it
/// are equal.
fn rested(view: &ViewTransform, size: Size) -> Rect {
    let side = |pixels: u32, centre: f64| {
        let mut length = f64::from(pixels) * view.zoom;
        if view.zoom < 1.0 {
            length = length.round().max(1.0);
        }
        let start = (centre - length / 2.0 - 0.5).ceil();
        (start as f32, length as f32)
    };
    let (x, width) = side(size.width, view.centre.x);
    let (y, height) = side(size.height, view.centre.y);
    Rect::new(x, y, width, height)
}

/// Films lie on whole pixels too, by a rule of their own.
fn rounded(view: &ViewTransform, size: Size) -> Rect {
    let side = |pixels: u32| ((f64::from(pixels) * view.zoom) as f32).round().max(1.0);
    let (width, height) = (side(size.width), side(size.height));
    let start = |centre: f64, side: f32| (centre as f32 - side / 2.0).round();
    let (x, y) = (start(view.centre.x, width), start(view.centre.y, height));
    Rect::new(x, y, width, height)
}

fn is_film(kind: MediaKind) -> bool {
    matches!(kind, MediaKind::Video | MediaKind::Audio)
}

/// No picture will come for this item.
pub(crate) fn is_hopeless(viewer: &ViewerState, engine: &Engine, item: ItemId) -> bool {
    #[cfg_attr(not(feature = "video"), expect(unused_mut))]
    let mut view = engine.view(item);
    #[cfg(feature = "video")]
    {
        viewer.film.correct(Some(item), &mut view);
        if viewer.film.is_sound() {
            return true;
        }
    }
    view.error.is_some() && viewer.view.is_some()
}

/// Stands in for the size of the file until that is known. `size` is that of the thumbnail, whose
/// shape is right. Below `edge` it is the size of the file too. Others are mostly larger than the
/// window.
pub(crate) fn guess_size(viewer: &mut ViewerState, item: ItemId, size: [u32; 2], edge: u32) {
    let is_small = size[0].max(size[1]) < edge;
    let factor = if is_small { 1 } else { 64 };
    let [width, height] = size.map(|side| side * factor);
    viewer.guess = Some((item, Size::new(width, height)));
}

/// The user has turned the picture, which its thumbnail does not show.
pub(crate) fn is_turned(viewer: &ViewerState, engine: &Engine, item: ItemId) -> bool {
    let turn = viewer.turns.get(&item);
    turn.is_some_and(|turn| *turn != engine.view(item).orientation)
}

/// What the user has turned beyond what the file says. `None` while the engine does not know the
/// file.
pub(crate) fn own_turn(viewer: &ViewerState, engine: &Engine, item: ItemId) -> Option<Orientation> {
    let Some(turn) = viewer.turns.get(&item) else {
        return Some(Orientation::Normal);
    };
    let view = engine.view(item);
    // A thumbnail is upright and says nothing about its file.
    let surface = view.surface;
    let picture = surface.filter(|key| !matches!(key.stage, SurfaceStage::Thumb(_)));
    picture.map(|_| after(view.orientation, *turn))
}

/// The best picture of the item that is on the GPU.
pub(crate) fn piece(
    viewer: &mut ViewerState,
    textures: &TexturePool,
    item: ItemId,
) -> Option<Piece> {
    if viewer.shown != Some(item) {
        return None;
    }
    if let Some(view) = viewer.view.as_ref().filter(|view| is_film(view.kind())) {
        let quad = view.quad()?;
        return Some(Piece {
            id: FILM,
            frame: quad.frame,
            orient: quad.orient,
        });
    }
    let (picture, orient) = {
        let stage = viewer.stage.borrow();
        (stage.picture?, stage.camera.view().orient)
    };
    let frame = textures.frame(&picture.key)?;
    // Thumbnails are stored upright already.
    let orient = match picture.key.stage {
        SurfaceStage::Thumb(_) => after(picture.orientation, orient),
        _ => orient,
    };
    Some(Piece {
        id: frame.revision,
        frame,
        orient,
    })
}

/// The turn that is left of `all` for a picture that was turned by `done`.
fn after(done: Orientation, all: Orientation) -> Orientation {
    let corners = [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]];
    let fits = |left: &Orientation| {
        let same = |corner| done.to_stored(left.to_stored(corner)) == all.to_stored(corner);
        corners.into_iter().all(same)
    };
    let mut turns = (1..=8).map(Orientation::from_exif);
    turns.find(fits).unwrap_or_default()
}

/// The view would draw this very picture now.
pub(crate) fn shows(viewer: &mut ViewerState, revision: u64) -> bool {
    let frame = viewer.view.as_mut().and_then(|view| view.surface().frame());
    frame.is_some_and(|frame| frame.revision == revision)
}

#[cfg(test)]
mod tests {
    use fm_canvas::FitMode;

    use super::*;

    #[test]
    fn the_flight_ends_on_whole_pixels_of_the_canvas() {
        let window = Rect::new(0.0, 32.0, 1201.0, 768.0);
        for (width, height) in [(6000, 4001), (333, 201), (300, 200)] {
            let size = Size::new(width, height);
            let rect = rested(&fit_view(FitMode::Shrink, size, window), size);
            assert_eq!(rect, window.fit([width, height]));
        }
    }

    #[test]
    fn a_turn_that_is_done_is_not_done_twice() {
        for exif in 1..=8 {
            let turn = Orientation::from_exif(exif);
            assert_eq!(after(turn, turn), Orientation::Normal);
            assert_eq!(after(Orientation::Normal, turn), turn);
        }
    }
}
