//! Asks before the program ends while files are still being copied, moved or deleted.

use std::cell::{Cell, RefCell};
use std::sync::{Mutex, MutexGuard, PoisonError};

use egui::Id;
use fm_engine::OpId;
use fm_ui::t;
use fm_ui::theme::{ControlKind, TextRole};
use fm_ui::widgets::{Dialog, DialogButton, Text};

use crate::commands::Command;
use crate::redraw::Dirty;
use crate::screen::{ScreenCx, ScreenOut};
use crate::state::WindowState;

/// Of all windows. An operation goes on when the window that has sent it is closed.
static RUNNING: Mutex<Vec<OpId>> = Mutex::new(Vec::new());

fn running() -> MutexGuard<'static, Vec<OpId>> {
    RUNNING.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Default)]
pub(super) struct State {
    /// The command that runs again when the user agrees.
    open: RefCell<Option<&'static str>>,
    agreed: Cell<bool>,
}

impl State {
    pub(super) fn is_open(&self) -> bool {
        self.open.borrow().is_some()
    }
}

pub(super) fn began(op: OpId) {
    running().push(op);
}

/// Every window hears of it. The question goes when there is nothing left to stop.
pub(super) fn ended(window: &mut WindowState, op: OpId) {
    let mut running = running();
    running.retain(|open| *open != op);
    if running.is_empty() && window.files.parts.leave.open.get_mut().take().is_some() {
        window.dirty = Dirty::all();
    }
}

/// Whether the program may end now. If not, the window shows a question, and its answer sends
/// `command` again.
pub(crate) fn may_end(window: &mut WindowState, command: &'static str) -> bool {
    let state = &mut window.files.parts.leave;
    if state.agreed.take() || running().is_empty() {
        return true;
    }
    *state.open.get_mut() = Some(command);
    window.dirty = Dirty::all();
    false
}

pub(super) fn show(ui: &mut egui::Ui, cx: &ScreenCx<'_>, out: &mut ScreenOut) {
    let state = &cx.window.files.parts.leave;
    let mut open = state.open.borrow_mut();
    let Some(command) = *open else {
        return;
    };
    let (title, stay, leave) = (t!("leave-ask"), t!("leave-stay"), t!("leave-stop"));
    let buttons = [
        DialogButton::new(&stay, ControlKind::Plain),
        DialogButton::new(&leave, ControlKind::Danger),
    ];
    let dialog = Dialog::new(Id::unique("files leave"), &title, &buttons, 0);
    let pressed = dialog.show(ui.ctx(), |ui| {
        ui.add(Text::new(t!("leave-text")).role(TextRole::Secondary).wrap());
    });
    let Some(pressed) = pressed else {
        return;
    };
    *open = None;
    if pressed == 1 {
        state.agreed.set(true);
        out.commands.push(Command::new(command));
    }
    ui.ctx().request_repaint();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::tests::Bench;
    use crate::state::Mode;

    #[test]
    fn a_running_copy_is_not_stopped_without_an_answer() {
        let mut bench = Bench::new(Mode::Browser);
        let window = &mut bench.window;
        assert!(may_end(window, "app.quit"));
        let op = OpId(7);
        began(op);
        assert!(!may_end(window, "app.quit"));
        assert!(window.files.asks());
        assert!(!may_end(window, "window.close"), "asked twice");
        window.files.parts.leave.agreed.set(true);
        assert!(may_end(window, "app.quit"));
        assert!(!may_end(window, "app.quit"), "agreed once");
        ended(window, op);
        assert!(!window.files.asks());
        assert!(may_end(window, "app.quit"));
    }
}
