//! The two places in a frame where a flight meets the rest of the window.

use fm_core::{GridSource as _, MediaKind, Orientation, TextureAlpha};
use fm_engine::Engine;
use fm_gpu::{GpuContext, Rect, SRGB_TO_REC2020, TexturePool, wgpu};
use fm_motion::{MotionMode, Step};
use fm_scene::{EyeLayout, SourceEncoding, SurfaceFrame};

use super::{Ends, Flights, Phase, Piece, Thumb, Want};
use crate::browser::morph as grid;
use crate::redraw::Dirty;
use crate::state::{Mode, WindowState};
use crate::viewer::morph as viewer;

/// The number of the plate that stands in for a thumbnail.
const PLATE: u64 = 0;

pub(crate) struct SyncCx<'a> {
    pub engine: &'a Engine,
    pub gpu: &'a GpuContext,
    pub textures: Option<&'a TexturePool>,
    /// Area of the picture in the viewer, in physical pixels of the window.
    pub viewport: Rect,
    pub height: f32,
    pub scale: f32,
    pub step: Step,
    /// sRGB colour of a cell without a thumbnail.
    pub plate: [u8; 4],
}

/// Starts and moves the flight. Before the pass of egui, so that the grid leaves the right cell
/// empty, and after both screens have taken in the new state.
pub(crate) fn sync(window: &mut WindowState, cx: &SyncCx<'_>) {
    let mut flights: Flights = std::mem::take(&mut window.flights);
    if let Some(textures) = cx.textures
        && let Some(want) = flights.take_want()
    {
        start(window, &mut flights, want, cx, textures);
    }
    if let Some(flight) = &flights.flight {
        let is_closing = flight.phase == Phase::Closing;
        let is_browser = window.mode == Mode::Browser;
        // Next and previous are a cut, and whatever else changes the screen is one too.
        let is_cut = is_closing != is_browser || !is_browser && window.focus != Some(flight.item);
        if is_cut || cx.textures.is_none() {
            flights.finish();
        }
    }
    if let (Some(flight), Some(textures)) = (&flights.flight, cx.textures) {
        let item = flight.item;
        let is_turned = viewer::is_turned(&window.viewer, cx.engine, item);
        let (cell, thumb) = grid::cell(window, cx.engine, textures, item, cx.scale);
        let ends = Ends {
            viewer: viewer::place(window, cx.engine, item, cx.viewport),
            // The thumbnail does not show the turn.
            cell: cell.filter(|_| !is_turned),
            thumb,
            height: cx.height,
        };
        if flights.step(cx.step, &ends) {
            window.dirty |= Dirty::FLIGHT | Dirty::MEDIA;
        }
    }
    if flights.back {
        window.dirty |= Dirty::CHROME;
    }
    // Set in the frame in which the flight ends, so that cell and picture change places at once.
    let hidden = flights.hidden();
    if window.browser.grid.hidden != hidden {
        window.browser.grid.hidden = hidden;
        if window.mode == Mode::Browser {
            window.dirty |= Dirty::BROWSER;
        }
    }
    window.flights = flights;
}

fn start(
    window: &mut WindowState,
    flights: &mut Flights,
    want: Want,
    cx: &SyncCx<'_>,
    textures: &TexturePool,
) {
    let mode = cx.step.mode;
    let seen = flights.seen.take();
    match want {
        Want::Open { item, from } => {
            let (cell, thumb) = grid::cell(window, cx.engine, textures, item, cx.scale);
            if cell.is_none() {
                return;
            }
            // Without the picture nobody knows how much of its turn is that of the file.
            let Some(turn) = viewer::own_turn(&window.viewer, cx.engine, item) else {
                return;
            };
            let piece = match thumb {
                // The thumbnail does not show the turn of the user.
                Thumb::Ready(piece) => Piece {
                    orient: turn,
                    ..piece
                },
                // Sound has no picture that could take the place of the plate.
                _ if !is_picture(window, cx.engine, item) => return,
                _ => Piece {
                    id: PLATE,
                    frame: plate(cx.gpu, cx.plate),
                    orient: Orientation::Normal,
                },
            };
            let (size, edge) = if piece.id == PLATE {
                ([from.width as u32, from.height as u32], 0)
            } else {
                (piece.frame.size, grid::edge(window, cx.scale))
            };
            viewer::guess_size(&mut window.viewer, item, size, edge);
            flights.start(item, Phase::Opening, turned_in(from, turn), piece, mode);
        }
        Want::Close { item } | Want::Grab { item } => {
            let Some((_, place, piece)) = seen.filter(|(seen, ..)| *seen == item) else {
                return;
            };
            if let Want::Grab { .. } = want {
                flights.start(item, Phase::Dragging, place, piece, mode);
            } else if mode != MotionMode::Off {
                grid::set_shape(window, cx.engine, item, place, cx.scale);
                flights.start(item, Phase::Closing, place, piece, mode);
            }
        }
    }
}

/// The place of a picture in its cell after a turn. On its side it fills less of the cell.
fn turned_in(cell: Rect, turn: Orientation) -> Rect {
    if !turn.swaps_axes() || cell.width <= 0.0 || cell.height <= 0.0 {
        return cell;
    }
    let part = (cell.width / cell.height).min(cell.height / cell.width);
    let (width, height) = (cell.height * part, cell.width * part);
    Rect::new(
        cell.x + (cell.width - width) / 2.0,
        cell.y + (cell.height - height) / 2.0,
        width,
        height,
    )
}

fn is_picture(window: &WindowState, engine: &Engine, item: fm_core::ItemId) -> bool {
    let set = window.set.and_then(|set| engine.snapshot(set));
    let kind = set.and_then(|set| Some(set.row(item)?.kind));
    let has_film = cfg!(feature = "video") && kind == Some(MediaKind::Video);
    has_film || kind == Some(MediaKind::Image)
}

/// One pixel in the colour of an empty cell.
fn plate(gpu: &GpuContext, color: [u8; 4]) -> SurfaceFrame {
    let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("plate"),
        size: wgpu::Extent3d::default(),
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    gpu.queue.write_texture(
        texture.as_image_copy(),
        &color,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(4),
            rows_per_image: None,
        },
        wgpu::Extent3d::default(),
    );
    SurfaceFrame {
        view: texture.create_view(&wgpu::TextureViewDescriptor::default()),
        size: [1, 1],
        encoding: SourceEncoding::SrgbHardware,
        to_working: SRGB_TO_REC2020,
        alpha: TextureAlpha::Opaque,
        gain_map: None,
        eyes: EyeLayout::Mono,
        revision: PLATE,
        generation: gpu.generation,
        lease: None,
    }
}

/// After the surface of the viewer was prepared: hands its newest picture to the flight, and ends
/// a flight that has arrived. Then the viewer draws the picture in this same frame.
pub(crate) fn compose(
    window: &mut WindowState,
    engine: &Engine,
    textures: &TexturePool,
    viewport: Rect,
) {
    let Some(item) = window.focus else { return };
    let piece = viewer::piece(&mut window.viewer, textures, item);
    if let Some(flight) = &window.flights.flight {
        if flight.phase == Phase::Closing || flight.item != item {
            return;
        }
        let rests = flight.rests;
        match &piece {
            Some(piece) => {
                if window.flights.offer(piece.clone()) {
                    window.dirty |= Dirty::FLIGHT;
                }
                if viewer::shows(&mut window.viewer, piece.frame.revision) {
                    window.flights.land(piece.id);
                }
            }
            // The viewer says what is wrong with the file.
            None if rests && viewer::is_hopeless(&window.viewer, engine, item) => {
                window.flights.finish();
            }
            None => {}
        }
    }
    if window.flights.flight.is_none() {
        let place = viewer::place(window, engine, item, viewport);
        let seen = place.zip(piece);
        window.flights.seen = seen.map(|(place, piece)| (item, place, piece));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turned_picture_starts_inside_of_its_cell() {
        let cell = Rect::new(100.0, 50.0, 200.0, 100.0);
        assert_eq!(turned_in(cell, Orientation::Rotate180), cell);
        let turned = Rect::new(175.0, 50.0, 50.0, 100.0);
        assert_eq!(turned_in(cell, Orientation::Rotate90), turned);
        let high = Rect::new(0.0, 0.0, 100.0, 200.0);
        let turned = Rect::new(0.0, 75.0, 100.0, 50.0);
        assert_eq!(turned_in(high, Orientation::Rotate270), turned);
    }
}
