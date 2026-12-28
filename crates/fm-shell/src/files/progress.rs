//! How far an operation is, in the status bar.

use egui::{Align2, Rect, Role, Sense, Ui, UiBuilder, WidgetInfo, pos2, vec2};
use fm_engine::{FileProgress, OpId};
use fm_ui::t;
use fm_ui::text::{counter, file_size};
use fm_ui::theme::{TextStyle, icon, space};
use fm_ui::widgets::IconButton;

use crate::commands::Command;
use crate::redraw::Dirty;
use crate::screen::{ScreenCx, ScreenOut};
use crate::state::WindowState;

#[derive(Default)]
pub(super) struct State {
    /// The engine does one after the other, so there is only one that goes on.
    now: Option<(OpId, FileProgress)>,
}

pub(super) fn changed(window: &mut WindowState, op: OpId, progress: &FileProgress) {
    window.files.parts.progress.now = Some((op, progress.clone()));
    window.dirty |= Dirty::BROWSER | Dirty::CHROME;
}

pub(super) fn ended(window: &mut WindowState, op: OpId) {
    let now = &mut window.files.parts.progress.now;
    now.take_if(|(open, _)| *open == op);
}

/// Draws at the right end of `area`, which is free, and returns what is left of it.
pub(crate) fn show(ui: &mut Ui, cx: &ScreenCx<'_>, area: Rect, out: &mut ScreenOut) -> Rect {
    let Some((_, progress)) = &cx.window.files.parts.progress.now else {
        return area;
    };
    let (done, total) = (progress.done, progress.total);
    let text = if progress.bytes_left > 0 {
        let size = file_size(progress.bytes_left);
        t!("transfer-progress", done = done, total = total, size = size)
    } else {
        // Files that only get another place on the same drive.
        counter(done as usize, total as usize, true)
    };
    let side = area.height();
    let corner = pos2(area.right() - space::S8 - side, area.top());
    let button = Rect::from_min_size(corner, vec2(side, side));
    let builder = UiBuilder::new().max_rect(button).id_salt("stop files");
    let name = t!("transfer-cancel");
    let stop = ui.scope_builder(builder, |ui| {
        ui.add(IconButton::new(icon::X, &name).small())
    });
    if stop.inner.clicked() {
        out.commands.push(Command::new("files.cancel"));
    }
    let color = cx.theme.color.text_secondary;
    let line = TextStyle::Figure.line(&*text, color, f32::INFINITY);
    let galley = ui.painter().layout_job(line);
    let right = pos2(button.left() - space::S4, area.center().y);
    let rect = Align2::RIGHT_CENTER.anchor_size(right, galley.size());
    let response = ui.interact(rect, ui.scope_id().with("progress"), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, &text));
    ui.painter().galley(rect.min, galley, color);
    area.with_max_x(rect.left())
}
