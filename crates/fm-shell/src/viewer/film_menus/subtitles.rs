//! Subtitle tracks and their look.

use fm_core::MediaKind;
use fm_ui::controller::{ControlAction, ControlMenu};
use fm_ui::t;
use fm_ui::theme::icon;
use fm_ui::widgets::MenuEntry;
use fm_video::TrackKind;

use super::{MenuCx, track_entries, track_name};
use crate::commands::Command;
use crate::commands::playback::{FONT, NO_BOX};
use crate::input::Keymap;
use crate::viewer::subtitle_room::{second, tracks};

const LOOK: &str = "playback.subtitle_look";
const SIZES: [f32; 7] = [0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 3.0];
/// Names of typefaces are the same in every language.
const FONTS: [&str; 5] = [
    "Arial",
    "Verdana",
    "Georgia",
    "Times New Roman",
    "Courier New",
];

pub(super) fn menu(cx: &MenuCx<'_>) -> Option<ControlMenu> {
    const COMMAND: &str = "playback.set_subtitle";
    if cx.kind != MediaKind::Video {
        return None;
    }
    let now = cx.now;
    let all = track_entries(now, TrackKind::Subtitle, COMMAND);
    let off = ControlAction::with(COMMAND, 0);
    let mut entries = if all.is_empty() {
        vec![MenuEntry::item(off, t!("playback-no-subtitles")).disabled("")]
    } else {
        let is_on = now.subtitles_shown && tracks(now).any(|track| track.chosen);
        let off = MenuEntry::item(off, t!("playback-off")).checked(!is_on);
        [off].into_iter().chain(all).collect()
    };
    let load = ControlAction::new("playback.load_subtitle");
    entries.push(MenuEntry::Line);
    entries.push(with_key(load, t!("subtitles-load")));
    entries.extend(second_menu(cx));
    entries.push(MenuEntry::Line);
    entries.extend(look(cx));
    Some(ControlMenu {
        slider: None,
        title: t!("playback-subtitles"),
        text: t!("playback-subtitles"),
        icon: Some(icon::SUBTITLES),
        entries,
    })
}

pub(super) fn with_key(action: ControlAction, title: String) -> MenuEntry<ControlAction> {
    let command = Command {
        arg: action.arg.clone().map(Into::into),
        ..Command::new(action.command)
    };
    let key = Keymap::current().keys_of(&command).next();
    let key = key.map(|key| key.to_string());
    let entry = MenuEntry::item(action, title);
    match key {
        Some(key) => entry.key(key),
        None => entry,
    }
}

/// For a film with more than one track.
fn second_menu(cx: &MenuCx<'_>) -> Option<MenuEntry<ControlAction>> {
    const COMMAND: &str = "playback.second_subtitle";
    let others = || tracks(cx.now).filter(|track| !track.chosen);
    if tracks(cx.now).count() < 2 {
        return None;
    }
    let shown = second(cx.now);
    let off = MenuEntry::item(ControlAction::with(COMMAND, 0), t!("playback-off"));
    let tracks = others().map(|track| {
        let action = ControlAction::with(COMMAND, track.id);
        MenuEntry::item(action, track_name(track)).checked(shown == Some(track.id))
    });
    Some(MenuEntry::SubMenu {
        title: t!("subtitles-second"),
        entries: [off.checked(shown.is_none())]
            .into_iter()
            .chain(tracks)
            .collect(),
    })
}

fn look(cx: &MenuCx<'_>) -> [MenuEntry<ControlAction>; 7] {
    let value = |name: &str| cx.now.watched.get(name).map_or("", String::as_str);
    let scale: f32 = value("sub-scale").parse().unwrap_or(1.0);
    let sizes = SIZES.into_iter().map(|size| {
        let title = t!("view-percent", value = format!("{:.0}", size * 100.0));
        let action = ControlAction::with(LOOK, format!("scale {size}"));
        MenuEntry::item(action, title).checked((size - scale).abs() < 0.005)
    });

    let place = "playback.subtitle_position";
    let places = [
        with_key(ControlAction::with(place, -1), t!("subtitles-higher")),
        with_key(ControlAction::with(place, 1), t!("subtitles-lower")),
        MenuEntry::item(
            ControlAction::with(LOOK, "position 100"),
            t!("subtitles-usual-place"),
        ),
    ];
    let delay = "playback.subtitle_delay";
    let delays = [
        with_key(ControlAction::with(delay, -0.1), t!("subtitles-earlier")),
        with_key(ControlAction::with(delay, 0.1), t!("subtitles-later")),
        MenuEntry::item(
            ControlAction::with("playback.set_subtitle_delay", 0),
            t!("subtitles-no-delay"),
        ),
    ];

    let font = value("sub-font");
    let usual = MenuEntry::item(
        ControlAction::with(LOOK, "font"),
        t!("subtitles-usual-font"),
    );
    let is_own = !font.is_empty() && font != FONT && !FONTS.contains(&font);
    let fonts = FONTS.into_iter().chain(is_own.then_some(font));
    let fonts = fonts.map(|name| {
        let action = ControlAction::with(LOOK, format!("font {name}"));
        MenuEntry::item(action, name).checked(name == font)
    });

    let color = value("sub-color").to_lowercase();
    let colors = [
        ("ffffff", t!("subtitles-white")),
        ("ffff00", t!("subtitles-yellow")),
        ("c0c0c0", t!("subtitles-grey")),
        ("00ffff", t!("subtitles-cyan")),
        ("00ff00", t!("subtitles-green")),
    ];
    let colors = colors.into_iter().map(|(code, title)| {
        let action = ControlAction::with(LOOK, format!("color #{code}"));
        MenuEntry::item(action, title).checked(color.ends_with(code))
    });
    let back = value("sub-back-color");
    let has_box = !back.is_empty() && back != NO_BOX;
    let is_forced = value("sub-ass-override") == "force";
    [
        MenuEntry::SubMenu {
            title: t!("subtitles-size"),
            entries: sizes.collect(),
        },
        MenuEntry::SubMenu {
            title: t!("subtitles-position"),
            entries: places.into(),
        },
        MenuEntry::SubMenu {
            title: t!("subtitles-delay"),
            entries: delays.into(),
        },
        MenuEntry::SubMenu {
            title: t!("subtitles-font"),
            entries: [usual.checked(font == FONT)]
                .into_iter()
                .chain(fonts)
                .collect(),
        },
        MenuEntry::SubMenu {
            title: t!("subtitles-color"),
            entries: colors.collect(),
        },
        MenuEntry::item(ControlAction::with(LOOK, "box"), t!("subtitles-box")).checked(has_box),
        MenuEntry::item(ControlAction::with(LOOK, "styled"), t!("subtitles-styled"))
            .checked(is_forced),
    ]
}
