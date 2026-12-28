//! Sound tracks and devices.

use fm_ui::controller::{ControlAction, ControlMenu};
use fm_ui::t;
use fm_ui::theme::icon;
use fm_ui::widgets::MenuEntry;
use fm_video::TrackKind;

use super::{MenuCx, track_entries};
use crate::commands::playback::{Device, devices};

pub(super) fn menu(cx: &MenuCx<'_>) -> Option<ControlMenu> {
    const COMMAND: &str = "playback.set_audio";
    let mut entries = track_entries(cx.now, TrackKind::Audio, COMMAND);
    if entries.is_empty() {
        let none = ControlAction::with(COMMAND, 0);
        entries.push(MenuEntry::item(none, t!("playback-no-sound")).disabled(""));
    }
    let device = |name: &str| cx.now.watched.get(name).map(String::as_str);
    let chosen = device("audio-device").unwrap_or("auto");
    let devices = device("audio-device-list").map(devices).unwrap_or_default();
    if !devices.is_empty() {
        let entry = |one: Device| {
            let title = match one.name.as_str() {
                "auto" => t!("playback-device-auto"),
                _ if one.title.is_empty() => one.name.clone(),
                _ => one.title,
            };
            let is_chosen = one.name == chosen;
            let action = ControlAction::with("playback.set_device", one.name);
            MenuEntry::item(action, title).checked(is_chosen)
        };
        entries.push(MenuEntry::Line);
        entries.push(MenuEntry::SubMenu {
            title: t!("playback-device"),
            entries: devices.into_iter().map(entry).collect(),
        });
    }
    Some(ControlMenu {
        slider: None,
        title: t!("playback-audio"),
        text: t!("playback-audio"),
        icon: Some(icon::MUSIC_NOTE),
        entries,
    })
}
