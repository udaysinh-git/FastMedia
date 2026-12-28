//! What stands in place of the grid: an empty folder, an error, a drive that is gone.

use fm_core::{ListState, SetSnapshot, VfsErrorKind};
use fm_ui::t;
use fm_ui::theme::icon;
use fm_ui::widgets::Message;

use super::header::command;
use super::{BrowserState, filter};
use crate::args::remote_url;
use crate::commands::Command;
use crate::files;
use crate::places;
use crate::screen::ScreenCx;

pub(super) fn in_middle(ui: &mut egui::Ui, area: egui::Rect, message: &Message) -> Option<usize> {
    let builder = egui::UiBuilder::new().max_rect(area).id_salt("message");
    ui.scope_builder(builder, |ui| message.show(ui)).inner
}

/// A folder without anything to show, and the ways out of it.
fn nothing(
    browser: &BrowserState,
    set: Option<&SetSnapshot>,
    is_remote: bool,
    can_change: bool,
    message: &mut Message,
) -> Vec<Command> {
    if filter::is_narrowed(browser) {
        message.icon = Some(icon::MAGNIFYING_GLASS);
        message.title = t!("filter-nothing");
        message.actions = vec![t!("filter-clear")];
        return vec![command("browse.filter", "")];
    }
    message.title = t!("view-empty");
    let mut commands = Vec::new();
    let hidden = set.map_or(0, |set| filter::hidden(browser, set));
    if hidden > 0 {
        message.text = Some(t!("empty-hidden", count = hidden));
        message.actions.push(t!("empty-show"));
        commands.push(Command::new("browse.hidden_files"));
    }
    if is_remote && !can_change {
        return commands;
    }
    // Two buttons are enough.
    if hidden == 0 {
        message.actions.push(t!("empty-new-folder"));
        commands.push(Command::new("files.new_folder"));
    }
    message.actions.push(t!("empty-paste"));
    commands.push(Command::new("files.paste"));
    commands
}

/// What stands in place of the grid, and what its buttons do.
pub(super) fn message(
    browser: &BrowserState,
    cx: &ScreenCx<'_>,
    set: Option<&SetSnapshot>,
) -> (Message, Vec<Command>) {
    let mut message = Message {
        icon: Some(icon::FOLDER),
        ..Message::default()
    };
    let trail = browser.folder().map(places::trail).unwrap_or_default();
    let name = trail.first().map_or("", |(name, _)| name.as_str());
    let is_remote = browser.folder().is_some_and(|at| remote_url(at).is_some());
    let error = match (&browser.trouble, set.map(|set| &set.state)) {
        (Some(trouble), _) => &trouble.error,
        (None, Some(ListState::Partial(error))) => error,
        (None, Some(_)) => {
            let folder = files::done::folder(cx.window, cx.engine);
            let servers = cx.engine.servers();
            let can_change = folder.is_some_and(|folder| !servers.is_folder_read_only(&folder));
            let commands = nothing(browser, set, is_remote, can_change, &mut message);
            return (message, commands);
        }
        (None, None) => {
            message.title = match &cx.window.viewer.failed {
                Some(text) => text.clone(),
                None => t!("browse-no-folder"),
            };
            return (message, Vec::new());
        }
    };
    if !is_remote {
        if browser.folder().is_some_and(places::is_removed) {
            message.icon = Some(icon::WARNING);
            message.title = t!("browse-drive-removed");
            let Some(first) = places::first_local() else {
                return (message, Vec::new());
            };
            let name = places::trail(&first).into_iter().next();
            let name = name.map(|(name, _)| name).unwrap_or_default();
            message.actions = vec![t!("browse-go-to-folder", name = name)];
            let open = Command {
                arg: Some(first.to_string_lossy().into()),
                ..Command::new("places.open")
            };
            return (message, vec![open]);
        }
        if error.kind == VfsErrorKind::PermissionDenied {
            message.icon = Some(icon::LOCK);
            message.title = t!("view-no-permission", name = name);
        } else {
            message.icon = Some(icon::WARNING);
            message.title = t!("view-unreadable", name = name);
            message.detail = Some(error.to_string());
        }
        message.actions = vec![t!("view-try-again")];
        return (message, vec![Command::new("browse.reload")]);
    }
    message.title = t!("browse-not-opened", name = name);
    message.text = Some(places::explain(error));
    message.detail = places::reason(error);
    message.actions = vec![t!("view-try-again")];
    let mut commands = vec![Command::new("places.retry")];
    message.icon = Some(match error.kind {
        VfsErrorKind::AuthNeeded | VfsErrorKind::AuthFailed => {
            message.actions.insert(0, t!("places-sign-in"));
            commands.insert(0, Command::new("places.sign_in"));
            icon::LOCK
        }
        VfsErrorKind::PermissionDenied => icon::LOCK,
        VfsErrorKind::Offline | VfsErrorKind::TimedOut | VfsErrorKind::ConnectionLost => {
            icon::WIFI_SLASH
        }
        _ => icon::WARNING,
    });
    (message, commands)
}
