//! What a folder does while it changes on the disk: new files wait when the grid would jump under
//! the user, and the focus goes on from a file that is gone.

use std::sync::Arc;

use egui::{Align, Layout, Rect, Ui, UiBuilder};
use fm_core::{EntryFlags, GridSource as _, SetId, SetSnapshot};
use fm_engine::{Command as EngineCommand, Engine, Event};
use fm_ui::t;
use fm_ui::theme::{ControlKind, space};
use fm_ui::widgets::Button;

use super::BrowserState;
use crate::browser;
use crate::commands::{Command, CommandCx, CommandDef, CommandState, Contexts, Outcome, Repeat};
use crate::redraw::Dirty;
use crate::screen::{ScreenCx, ScreenOut};
use crate::state::{Mode, WindowState};

pub(crate) const COMMANDS: &[CommandDef] = &[CommandDef {
    name: "browse.accept_new",
    contexts: Contexts::BROWSER,
    repeat: Repeat::Ignored,
    menu: None,
    palette: true,
    run: accept,
    state: |cx| match waiting(&cx.window.browser) {
        Some(_) => CommandState::Enabled,
        None => CommandState::Disabled(NOTHING),
    },
}];

const NOTHING: fm_ui::TextId = fm_ui::text_id!("watch-nothing");

#[derive(Default)]
pub(crate) struct State {
    /// As the engine knows it.
    sent: Option<(SetId, bool)>,
    /// New files that wait.
    waiting: Option<(SetId, u32)>,
    /// The set in the last frame.
    before: Option<Arc<SetSnapshot>>,
}

/// The number of new files that wait in the folder of the window.
fn waiting(browser: &BrowserState) -> Option<(SetId, u32)> {
    let waiting = browser.parts.additions.waiting;
    waiting.filter(|(set, count)| *count > 0 && browser.set == Some(*set))
}

/// In each frame: tells the engine with `HoldAdditions` whether new files have to wait.
pub(super) fn sync(window: &mut WindowState, engine: &Engine) {
    let Some(set) = browser::current(window, engine) else {
        return;
    };
    let grid = &window.browser.grid;
    let is_busy = grid.scroll() > 0.0 || !grid.selection.is_empty() || grid.rename.is_some();
    let hold = is_busy && window.settings.browser.watch;
    let state = &mut window.browser.parts.additions;
    if state.sent != Some((set.id, hold)) {
        state.sent = Some((set.id, hold));
        let set = set.id;
        engine.send(EngineCommand::HoldAdditions { set, hold });
    }
    let before = state.before.replace(Arc::clone(&set));
    if let Some(before) = before.filter(|old| old.id == set.id && old.rev != set.rev) {
        go_on(window, &before, &set);
    }
}

/// The file in focus is gone, so the one after it takes over, or else the one before.
fn go_on(window: &mut WindowState, before: &SetSnapshot, set: &SetSnapshot) {
    let Some(focus) = window.focus.filter(|_| window.mode == Mode::Browser) else {
        return;
    };
    let is_gone = set
        .row(focus)
        .is_some_and(|row| row.flags.contains(EntryFlags::DELETED));
    let Some(at) = before.index_of(focus).filter(|_| is_gone) else {
        return;
    };
    let stays = |index: &usize| {
        let item = before.item_at(*index);
        item.filter(|item| set.index_of(*item).is_some())
    };
    let mut after = at + 1..before.len();
    let next = after.find_map(|index| stays(&index));
    let next = next.or_else(|| (0..at).rev().find_map(|index| stays(&index)));
    window.focus = next;
    let selection = &mut window.browser.grid.selection;
    if selection.contains(focus) {
        selection.retain(set);
        if let Some(next) = next.filter(|_| selection.is_empty()) {
            selection.only(next);
        }
    }
    window.dirty |= Dirty::BROWSER;
}

pub(super) fn event(window: &mut WindowState, event: &Event) {
    if let Event::PendingAdditions { set, count } = event
        && window.browser.set == Some(*set)
    {
        window.browser.parts.additions.waiting = Some((*set, *count));
        window.dirty |= Dirty::BROWSER;
    }
}

fn accept(cx: &mut CommandCx<'_>) -> Outcome {
    let Some((set, _)) = waiting(&cx.window.browser) else {
        return Outcome::Refused(NOTHING);
    };
    cx.engine.send(EngineCommand::AcceptPending { set });
    let snapshot = browser::current(cx.window, cx.engine);
    let at = cx.window.focus.and_then(|item| snapshot?.index_of(item));
    if at.is_some_and(|at| cx.window.browser.grid.visible().contains(&at)) {
        // What the user looks at stays on screen.
        browser::follow_focus(cx.window);
    }
    cx.window.dirty |= Dirty::BROWSER;
    Outcome::Done
}

/// The button "4 new items" over the upper edge of the grid.
pub(super) fn show(
    ui: &mut Ui,
    _cx: &ScreenCx<'_>,
    browser: &mut BrowserState,
    area: Rect,
    out: &mut ScreenOut,
) {
    let Some((_, count)) = waiting(browser) else {
        return;
    };
    let builder = UiBuilder::new()
        .max_rect(area.shrink(space::S12))
        .id_salt("new items")
        .layout(Layout::top_down(Align::Center));
    let text = t!("watch-new", count = count);
    let button = Button::new(&text).kind(ControlKind::Primary);
    if ui
        .scope_builder(builder, |ui| ui.add(button))
        .inner
        .clicked()
    {
        out.commands.push(Command::new("browse.accept_new"));
    }
}

#[cfg(test)]
mod tests {
    use fm_core::ViewId;

    use super::*;

    #[test]
    fn new_files_count_only_in_their_folder() {
        let mut window = WindowState::new(ViewId(0), Mode::Browser);
        window.browser.set = Some(SetId(1));
        let tell = |window: &mut WindowState, set, count| {
            let set = SetId(set);
            event(window, &Event::PendingAdditions { set, count });
        };
        tell(&mut window, 2, 4);
        assert_eq!(waiting(&window.browser), None);
        tell(&mut window, 1, 4);
        assert_eq!(waiting(&window.browser), Some((SetId(1), 4)));
        tell(&mut window, 1, 0);
        assert_eq!(waiting(&window.browser), None);
    }
}
