//! The bar below the grid: position, count and what is chosen.

use egui::{Align2, Rect, Role, Sense, Ui, WidgetInfo, pos2};
use fm_core::{GridSource as _, ItemId, ListState, SetSnapshot, VPath};
use fm_ui::t;
use fm_ui::text::{counter, file_size};
use fm_ui::theme::{TextStyle, space};

use super::{BrowserState, filter};
use crate::files::progress;
use crate::places;
use crate::screen::{ScreenCx, ScreenOut};

pub(super) fn show(
    ui: &mut Ui,
    cx: &ScreenCx<'_>,
    browser: &mut BrowserState,
    set: Option<&SetSnapshot>,
    focus: Option<ItemId>,
    area: Rect,
    out: &mut ScreenOut,
) {
    let color = &cx.theme.color;
    ui.painter().rect_filled(area, 0.0, color.panel);
    let area = progress::show(ui, cx, area, out);
    let is_old = |state: &ListState| !matches!(state, ListState::Complete);
    let folder = || {
        let set = set.filter(|set| browser.pending.is_none() && is_old(&set.state))?;
        set.store.location(set.item_at(0)?.slot)
    };
    let checked = folder().and_then(|mut at| {
        // The folder of the first file, which is the one on screen unless it shows folders below.
        let path = at.path.as_bytes();
        let end = path.iter().rposition(|byte| *byte == b'/')?;
        at.path = VPath::remote(&path[..end.max(1)]);
        places::checked(cx.engine, &at)
    });
    let status = browser.target().and_then(places::status);
    let texts: Vec<String> = [checked, status].into_iter().flatten().collect();
    if !texts.is_empty() {
        let text = texts.join("   ");
        let line = TextStyle::Figure.line(&*text, color.text_secondary, f32::INFINITY);
        let galley = ui.painter().layout_job(line);
        let right = pos2(area.right() - space::S16, area.center().y);
        let rect = Align2::RIGHT_CENTER.anchor_size(right, galley.size());
        let response = ui.interact(rect, ui.scope_id().with("place status"), Sense::hover());
        response.widget_info(|| WidgetInfo::labeled(Role::Label, true, &text));
        ui.painter().galley(rect.min, galley, color.text_secondary);
    }
    let Some(set) = set else { return };
    let complete = !matches!(set.state, ListState::Listing { .. });
    let first = match filter::count(browser, set) {
        Some(count) => count,
        None => position(set, focus, complete),
    };
    let mut x = area.left() + space::S16;
    for text in [Some(first), chosen(browser, set)].into_iter().flatten() {
        let line = TextStyle::Figure.line(&*text, color.text_secondary, f32::INFINITY);
        let galley = ui.painter().layout_job(line);
        let rect = Align2::LEFT_CENTER.anchor_size(pos2(x, area.center().y), galley.size());
        let response = ui.interact(
            rect,
            ui.scope_id().with(("status", x as i32)),
            Sense::hover(),
        );
        response.widget_info(|| WidgetInfo::labeled(Role::Label, true, &text));
        ui.painter().galley(rect.min, galley, color.text_secondary);
        x = rect.right() + space::S24;
    }
}

fn position(set: &SetSnapshot, focus: Option<ItemId>, complete: bool) -> String {
    match focus.and_then(|item| set.index_of(item)) {
        Some(index) => counter(index + 1, set.len(), complete),
        None => t!("browse-items", count = set.len()),
    }
}

/// `3 selected, 34.1 MB`
fn chosen(browser: &mut BrowserState, set: &SetSnapshot) -> Option<String> {
    let (selection, sum) = (&browser.grid.selection, &mut browser.sum);
    if selection.is_empty() {
        return None;
    }
    if sum.rev != set.rev || sum.of != *selection {
        let sizes = selection.items().filter_map(|item| set.row(item)?.size);
        sum.bytes = sizes.sum();
        sum.rev = set.rev;
        sum.of.clone_from(selection);
    }
    let count = selection.len();
    Some(if sum.bytes > 0 {
        t!(
            "browse-selected-size",
            count = count,
            size = file_size(sum.bytes)
        )
    } else {
        t!("browse-selected", count = count)
    })
}
