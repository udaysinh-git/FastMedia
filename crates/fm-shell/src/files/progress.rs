//! How far an operation is, in the status bar.

use egui::{Align2, Rect, Role, Sense, Ui, UiBuilder, WidgetInfo, pos2, vec2};
use fm_engine::{FileProgress, OpId};
use fm_ui::t;
use fm_ui::text::{counter, file_size};
use fm_ui::theme::{Icon, TextStyle, icon, space};
use fm_ui::widgets::IconButton;

use super::unfinished;
use crate::commands::Command;
use crate::redraw::Dirty;
use crate::screen::{ScreenCx, ScreenOut};
use crate::state::WindowState;

#[derive(Default)]
pub(super) struct State {
    /// The engine does one after the other on this computer, and one after the other with servers.
    /// The first of these is on screen.
    now: Vec<(OpId, FileProgress)>,
}

impl State {
    pub(super) fn shown(&self) -> Option<OpId> {
        self.now.first().map(|(op, _)| *op)
    }
}

pub(super) fn changed(window: &mut WindowState, op: OpId, progress: &FileProgress) {
    let now = &mut window.files.parts.progress.now;
    match now.iter_mut().find(|(open, _)| *open == op) {
        Some((_, old)) => old.clone_from(progress),
        None => now.push((op, progress.clone())),
    }
    window.dirty |= Dirty::BROWSER | Dirty::CHROME;
}

pub(super) fn ended(window: &mut WindowState, op: OpId) {
    let now = &mut window.files.parts.progress.now;
    now.retain(|(open, _)| *open != op);
}

/// Draws at the right end of `area`, which is free, and returns what is left of it.
pub(crate) fn show(ui: &mut Ui, cx: &ScreenCx<'_>, area: Rect, out: &mut ScreenOut) -> Rect {
    let Some((_, progress)) = cx.window.files.parts.progress.now.first() else {
        let count = unfinished::count();
        if count == 0 {
            return area;
        }
        let text = t!("transfer-unfinished", count = count);
        let discard = (icon::X, t!("transfer-discard"), "files.discard");
        let resume = (icon::PLAY_FILL, t!("transfer-resume"), "files.resume");
        return line(ui, cx, area, &text, [discard, resume], out);
    };
    let (done, total) = (progress.done, progress.total);
    let text = if progress.waits {
        t!("transfer-waits", done = done, total = total)
    } else if progress.bytes_left > 0 {
        let size = file_size(progress.bytes_left);
        t!("transfer-progress", done = done, total = total, size = size)
    } else {
        // Files that only get another place on the same drive.
        counter(done as usize, total as usize, true)
    };
    let cancel = (icon::X, t!("transfer-cancel"), "files.cancel");
    let pause = (icon::PAUSE_FILL, t!("transfer-pause"), "files.pause");
    let pause = cx.window.files.pausable().map(|_| pause);
    line(
        ui,
        cx,
        area,
        &text,
        [Some(cancel), pause].into_iter().flatten(),
        out,
    )
}

/// A text with buttons, the first one at the right end.
fn line(
    ui: &mut Ui,
    cx: &ScreenCx<'_>,
    area: Rect,
    text: &str,
    buttons: impl IntoIterator<Item = (Icon, String, &'static str)>,
    out: &mut ScreenOut,
) -> Rect {
    let side = area.height();
    let mut x = area.right() - space::S8;
    for (icon, name, command) in buttons {
        x -= side;
        let button = Rect::from_min_size(pos2(x, area.top()), vec2(side, side));
        let builder = UiBuilder::new().max_rect(button).id_salt(command);
        let button = ui.scope_builder(builder, |ui| ui.add(IconButton::new(icon, &name).small()));
        if button.inner.clicked() {
            out.commands.push(Command::new(command));
        }
    }
    let color = cx.theme.color.text_secondary;
    let line = TextStyle::Figure.line(text, color, f32::INFINITY);
    let galley = ui.painter().layout_job(line);
    let right = pos2(x - space::S4, area.center().y);
    let rect = Align2::RIGHT_CENTER.anchor_size(right, galley.size());
    let response = ui.interact(rect, ui.scope_id().with("progress"), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, text));
    ui.painter().galley(rect.min, galley, color);
    area.with_max_x(rect.left())
}
