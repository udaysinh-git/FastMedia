//! What a cell shows besides its thumbnail.

use egui::{Rect, Ui};
use fm_core::tune;
use fm_core::{GridSource as _, ItemId, MediaKind, PlaceId, SetSnapshot};
use fm_ui::grid::{CellFill, CellLook, Marks, kind_icon};
use fm_ui::theme::{icon, size};

use super::BrowserState;
use crate::files;
use crate::screen::ScreenCx;

/// Of the icon that stands for a folder.
const FOLDER: f32 = size::ICON_STATE * 2.0;

#[derive(Default)]
pub(crate) struct State {}

/// How a cell looks before its thumbnail is there: a plate with the shape of the picture.
pub(super) fn look(
    set: &SetSnapshot,
    item: ItemId,
    edge: f32,
    scale: f32,
    shape: Option<[f32; 2]>,
) -> CellLook {
    let row = set.row(item);
    let kind = row.map_or(MediaKind::Other, |row| row.kind);
    let details = set.details(item);
    let dimensions = details.and_then(|details| details.dimensions);
    let icon = kind_icon(kind);
    let size = match (dimensions, kind) {
        _ if let Some(shape) = shape => shape,
        (_, MediaKind::Folder) => [FOLDER; 2],
        (Some(size), _) => [size.width, size.height].map(|side| side as f32 / scale),
        (None, MediaKind::Image) => [edge, edge * 2.0 / 3.0],
        (None, MediaKind::Video) => [edge, edge * 9.0 / 16.0],
        _ => [edge; 2],
    };
    let bytes = row
        .and_then(|row| row.size)
        .filter(|_| kind != MediaKind::Folder);
    CellLook {
        size,
        fill: if kind == MediaKind::Folder {
            CellFill::Icon(icon)
        } else {
            CellFill::Plate(icon)
        },
        detail: {
            let bytes = bytes.map(fm_ui::text::file_size);
            let pixels = dimensions.map(|size| fm_ui::text::dimensions(size.width, size.height));
            match tune::SECOND_LINE.choice() {
                0 => pixels.or(bytes),
                1 => row.and_then(|row| row.mtime_ns).and_then(changed),
                2 => bytes,
                3 => pixels,
                _ => None,
            }
        },
        length: None,
        badge: None,
        sign: None,
        dim: false,
        marks: Marks::default(),
    }
}

/// The day and the time of the last change.
fn changed(ns: i64) -> Option<String> {
    fm_platform::local_time(ns.div_euclid(1_000_000_000)).map(crate::info::date)
}

/// Adds what the engine knows about the file. Called for each cell on screen in each pass, so it
/// only looks things up.
pub(super) fn finish(cx: &ScreenCx<'_>, set: &SetSnapshot, item: ItemId, look: &mut CellLook) {
    look.length = cx.engine.duration(item).map(fm_ui::text::duration);
    look_at_server(cx, set, item, look);
    if files::has_cut() {
        look.dim |= set
            .store
            .location(item.slot)
            .is_some_and(|at| files::is_cut(&at));
    }
}

/// A sign for files of a server that are on this computer.
fn look_at_server(cx: &ScreenCx<'_>, set: &SetSnapshot, item: ItemId, look: &mut CellLook) {
    let Some(at) = set.store.location(item.slot) else {
        return;
    };
    if at.place == PlaceId::LOCAL {
        return;
    }
    let servers = cx.engine.servers();
    if set
        .row(item)
        .is_some_and(|row| row.kind == MediaKind::Folder)
    {
        if servers.is_offline_folder(&at) {
            look.sign = Some(icon::PUSH_PIN);
        }
    } else if servers.is_here(&at) {
        look.sign = Some(icon::CLOUD_CHECK);
    }
}

/// The pointer is over this cell, whose picture is at `frame`.
pub(super) fn hover(
    _ui: &Ui,
    _cx: &ScreenCx<'_>,
    _browser: &mut BrowserState,
    _set: &SetSnapshot,
    _item: ItemId,
    _frame: Rect,
) {
}
