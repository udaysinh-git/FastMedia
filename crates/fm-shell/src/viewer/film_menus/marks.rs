//! Chapters and bookmarks.

use std::time::Duration;

use fm_ui::controller::{ControlAction, ControlMenu};
use fm_ui::theme::icon;
use fm_ui::widgets::MenuEntry;
use fm_ui::{t, text};

use super::MenuCx;

/// Times with a tick on the timeline. Batch 12 has the bookmarks of the file here.
pub(super) fn ticks(_cx: &MenuCx<'_>) -> Vec<Duration> {
    Vec::new()
}

pub(super) fn menu(cx: &MenuCx<'_>) -> Option<ControlMenu> {
    let now = cx.now;
    let chapters = &now.about.chapters;
    if chapters.is_empty() {
        return None;
    }
    let current = chapters.iter().rposition(|one| one.at <= now.position);
    let entry = |(index, chapter): (usize, &fm_video::Chapter)| {
        let title = chapter.title.clone();
        let number = (index + 1).to_string();
        let title = title.unwrap_or_else(|| t!("playback-chapter", number = number));
        let action = ControlAction::with("playback.seek_to", chapter.at.as_secs_f64());
        MenuEntry::item(action, title)
            .key(text::duration(chapter.at))
            .checked(current == Some(index))
    };
    Some(ControlMenu {
        slider: None,
        title: t!("playback-chapters"),
        text: t!("playback-chapters"),
        icon: Some(icon::LIST),
        entries: chapters.iter().enumerate().map(entry).collect(),
    })
}
