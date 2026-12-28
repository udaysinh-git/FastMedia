//! What a cell shows besides its thumbnail.

use std::time::{Duration, Instant};

use egui::{Popup, Rect, Ui};
use fm_config::SettingValue;
use fm_core::{
    EntryFlags, FormatId, GridSource as _, ItemId, Location, MediaKind, PlaceId, Row, SetSnapshot,
    tune,
};
use fm_engine::{FileTrouble, ThumbState};
use fm_ui::grid::{CellFill, CellLook, GridLayout, HoverCard, Marks, kind_icon};
use fm_ui::t;
use fm_ui::theme::{icon, size};

use super::{BrowserState, bucket};
use crate::commands::{CommandCx, CommandState, Outcome, Request, StateCx};
use crate::files;
use crate::screen::ScreenCx;

/// Of the icon that stands for a folder.
const FOLDER: f32 = size::ICON_STATE * 2.0;

/// The pointer rests on a cell for this long before its card appears.
const REST: Duration = Duration::from_millis(500);

/// The words of the setting `browser.cell`.
pub(super) const WHOLE: &str = "whole";
pub(super) const SQUARE: &str = "square";

/// The cell under the pointer.
#[derive(Default)]
pub(crate) struct State {
    over: Option<Over>,
}

struct Over {
    item: ItemId,
    since: Instant,
    /// Of egui, to see that the pointer was somewhere else in between.
    pass: u64,
    /// A click or the wheel sends the card away until the pointer comes back.
    is_off: bool,
}

/// Pictures and films fill a square. Everything else stays whole.
pub(crate) fn is_square() -> bool {
    tune::CELL_SHAPE.choice() == 1
}

/// `browse.cell` with a word of the setting. Without one it changes between the two.
pub(crate) fn choose_shape(cx: &mut CommandCx<'_>) -> Outcome {
    let word = match cx.arg {
        Some(word @ (WHOLE | SQUARE)) => word,
        Some(_) => return Outcome::Ignored,
        None if is_square() => WHOLE,
        None => SQUARE,
    };
    let Some(setting) = fm_config::schema::find(tune::CELL_SHAPE.key) else {
        return Outcome::Ignored;
    };
    let value = SettingValue::Text(word.into());
    let change = crate::settings::Change { setting, value };
    cx.requests.push(Request::Change(vec![change]));
    Outcome::Done
}

pub(crate) fn shape_state(_: &StateCx<'_>) -> CommandState {
    CommandState::Checked(is_square())
}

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
    let size = if is_square() && matches!(kind, MediaKind::Image | MediaKind::Video) {
        // A small picture is not made larger.
        let is_known = shape.is_some() || dimensions.is_some();
        [if is_known {
            size[0].min(size[1]).min(edge)
        } else {
            edge
        }; 2]
    } else {
        size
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
pub(super) fn finish(
    cx: &ScreenCx<'_>,
    set: &SetSnapshot,
    item: ItemId,
    edge: f32,
    look: &mut CellLook,
) {
    if let Some(row) = set.row(item) {
        let thumb = cx.engine.thumb(item, bucket(edge * cx.scale));
        let is_hopeless = thumb == ThumbState::Failed;
        let layout = GridLayout {
            edge,
            ..GridLayout::default()
        };
        let has_detail = layout.has_two_lines();
        if row.kind == MediaKind::Folder {
            let items = count(cx, set, item, &row);
            if has_detail {
                look.detail = items.map(|count| t!("cell-items", count = count));
            } else {
                // Beside the name, as there is no line below it.
                look.badge = items.map(|count| count.to_string());
            }
        } else if tune::BADGES.is_on() {
            look.length = cx.engine.duration(item).map(fm_ui::text::duration);
            look.badge = badge(row.name, row.kind, is_hopeless);
        }
        if has_detail
            && matches!(tune::SECOND_LINE.choice(), 0 | 3)
            && let Some(pixels) = pixels(cx, set, item, row.kind)
        {
            look.detail = Some(pixels);
        }
        look.sign = if row.flags.contains(EntryFlags::PLACEHOLDER) {
            Some(icon::CLOUD)
        } else {
            let trouble = cx.engine.thumb_facts(item).trouble;
            trouble.filter(|_| is_hopeless).map(|_| icon::WARNING)
        };
    }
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
    if at.place == PlaceId::LOCAL || look.sign.is_some() {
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

/// What stands beside the name of a file that has no length.
fn badge(name: &str, kind: MediaKind, is_hopeless: bool) -> Option<String> {
    let format = FormatId::from_name(name);
    if format.is_some_and(FormatId::is_raw) {
        return Some("RAW".into());
    }
    let is_named = match kind {
        MediaKind::Archive | MediaKind::Document | MediaKind::Model | MediaKind::Splat => true,
        MediaKind::Image => format == Some(FormatId::Gif),
        // Nobody knows its length.
        MediaKind::Audio => is_hopeless,
        _ => false,
    };
    let extension = name.rsplit_once('.').filter(|_| is_named);
    extension.map(|(_, extension)| extension.to_uppercase())
}

/// The items of a folder on a disk, once they are counted.
fn count(cx: &ScreenCx<'_>, set: &SetSnapshot, item: ItemId, row: &Row<'_>) -> Option<u32> {
    // The list of a folder in the cloud would be fetched for this.
    if !tune::FOLDER_COUNTS.is_on() || row.flags.contains(EntryFlags::PLACEHOLDER) {
        return None;
    }
    let folder = set.store.location(item.slot)?;
    Some(cx.engine.folder_facts(item.set, &folder)?.items)
}

fn pixels(cx: &ScreenCx<'_>, set: &SetSnapshot, item: ItemId, kind: MediaKind) -> Option<String> {
    let listed = set.details(item).and_then(|details| details.dimensions);
    let is_picture = matches!(kind, MediaKind::Image | MediaKind::Video);
    let seen = || cx.engine.thumb_facts(item).full_size;
    let size = listed.or_else(seen).filter(|_| is_picture)?;
    Some(fm_ui::text::dimensions(size.width, size.height))
}

/// The pointer is over this cell, whose picture is at `frame`.
pub(super) fn hover(
    ui: &Ui,
    cx: &ScreenCx<'_>,
    browser: &mut BrowserState,
    set: &SetSnapshot,
    item: ItemId,
    frame: Rect,
) {
    let pass = ui.ctx().cumulative_pass_nr();
    let over = &mut browser.parts.cell.over;
    let rests = over.take();
    let rests = rests.filter(|over| over.item == item && pass <= over.pass + 1);
    let mut now = rests.unwrap_or(Over {
        item,
        since: cx.now,
        pass,
        is_off: false,
    });
    now.pass = pass;
    now.is_off |= ui
        .input(|input| input.pointer.any_down() || input.smooth_scroll_delta() != egui::Vec2::ZERO)
        || Popup::is_any_open(ui.ctx());
    let shows = !now.is_off && tune::HOVER_CARD.is_on();
    let rested = cx.now.saturating_duration_since(now.since);
    *over = Some(now);
    if !shows {
        return;
    }
    if rested < REST {
        ui.ctx().request_repaint_after(REST - rested);
        return;
    }
    if let Some(card) = card(cx, browser, set, item) {
        card.show(ui, frame);
    }
}

fn card(
    cx: &ScreenCx<'_>,
    browser: &BrowserState,
    set: &SetSnapshot,
    item: ItemId,
) -> Option<HoverCard> {
    let row = set.row(item)?;
    let about = cx.engine.thumb_facts(item);
    let is_away = row.flags.contains(EntryFlags::PLACEHOLDER);
    let is_folder = row.kind == MediaKind::Folder;
    let edge = browser.edge() * cx.scale;
    let is_hopeless = cx.engine.thumb(item, bucket(edge)) == ThumbState::Failed;
    let trouble = about.trouble.filter(|_| is_hopeless && !is_away);
    let place = set.store.location(item.slot);
    let folder = place.filter(|_| browser.view.subfolders);
    let folder = folder.and_then(|at| parent(&at, browser));
    let facts = [
        trouble.map(|trouble| match trouble {
            FileTrouble::Damaged => t!("cell-damaged"),
            FileTrouble::Unsupported => t!("cell-unsupported"),
        }),
        is_away.then(|| t!("cell-in-cloud")),
        count(cx, set, item, &row)
            .filter(|_| is_folder)
            .map(|count| t!("cell-items", count = count)),
        pixels(cx, set, item, row.kind),
        cx.engine.duration(item).map(fm_ui::text::duration),
        row.size.filter(|_| !is_folder).map(fm_ui::text::file_size),
        row.mtime_ns.and_then(changed),
        folder.map(|folder| t!("cell-in-folder", folder = folder)),
    ];
    Some(HoverCard {
        name: row.name.to_owned(),
        facts: facts.into_iter().flatten().collect(),
    })
}

/// The way from the folder on screen to the one of a file. `None` for the same folder.
fn parent(file: &Location, browser: &BrowserState) -> Option<String> {
    let parent = file.path.as_local()?.parent()?;
    let below = parent.strip_prefix(browser.folder()?).unwrap_or(parent);
    let below = below.to_string_lossy();
    (!below.is_empty()).then(|| below.into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_badge_says_what_the_name_does_not_show() {
        let badge = |name| badge(name, MediaKind::from_name(name), false);
        assert_eq!(badge("a.pdf").as_deref(), Some("PDF"));
        assert_eq!(badge("a.cbz").as_deref(), Some("CBZ"));
        assert_eq!(badge("a.glb").as_deref(), Some("GLB"));
        assert_eq!(badge("a.CR3").as_deref(), Some("RAW"));
        assert_eq!(badge("a.gif").as_deref(), Some("GIF"));
        for name in ["a.jpg", "a.mp4", "a.mp3", "a.txt"] {
            assert_eq!(badge(name), None, "{name}");
        }
    }
}

#[cfg(all(test, feature = "automation"))]
#[path = "cell_tests.rs"]
mod screen_tests;
