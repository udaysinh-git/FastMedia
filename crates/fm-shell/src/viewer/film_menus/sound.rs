//! Sound tracks.

use fm_ui::controller::{ControlAction, ControlMenu};
use fm_ui::t;
use fm_ui::theme::icon;
use fm_ui::widgets::MenuEntry;
use fm_video::TrackKind;

use super::{MenuCx, track_entries};

pub(super) fn menu(cx: &MenuCx<'_>) -> Option<ControlMenu> {
    const COMMAND: &str = "playback.set_audio";
    let mut entries = track_entries(cx.now, TrackKind::Audio, COMMAND);
    if entries.is_empty() {
        let none = ControlAction::with(COMMAND, 0);
        entries.push(MenuEntry::item(none, t!("playback-no-sound")).disabled(""));
    }
    Some(ControlMenu {
        title: t!("playback-audio"),
        text: t!("playback-audio"),
        icon: Some(icon::MUSIC_NOTE),
        entries,
    })
}
