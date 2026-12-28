//! Subtitle tracks.

use fm_core::MediaKind;
use fm_ui::controller::{ControlAction, ControlMenu};
use fm_ui::t;
use fm_ui::theme::icon;
use fm_ui::widgets::MenuEntry;
use fm_video::TrackKind;

use super::{MenuCx, track_entries};

pub(super) fn menu(cx: &MenuCx<'_>) -> Option<ControlMenu> {
    const COMMAND: &str = "playback.set_subtitle";
    if cx.kind != MediaKind::Video {
        return None;
    }
    let now = cx.now;
    let tracks = track_entries(now, TrackKind::Subtitle, COMMAND);
    let off = ControlAction::with(COMMAND, 0);
    let entries = if tracks.is_empty() {
        vec![MenuEntry::item(off, t!("playback-no-subtitles")).disabled("")]
    } else {
        let mut all = now.about.tracks.iter();
        let is_on = now.subtitles_shown
            && all.any(|track| track.kind == TrackKind::Subtitle && track.chosen);
        let off = MenuEntry::item(off, t!("playback-off")).checked(!is_on);
        [off].into_iter().chain(tracks).collect()
    };
    Some(ControlMenu {
        title: t!("playback-subtitles"),
        text: t!("playback-subtitles"),
        icon: Some(icon::SUBTITLES),
        entries,
    })
}
