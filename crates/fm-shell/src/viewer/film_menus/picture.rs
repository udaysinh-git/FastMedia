//! Shape, turns, colours and the decoder of a film.

use fm_core::MediaKind;
use fm_ui::controller::{ControlAction, ControlMenu};
use fm_ui::t;
use fm_ui::theme::icon;
use fm_ui::widgets::MenuEntry;

use super::MenuCx;
use super::subtitles::with_key;
use crate::viewer::film_picture::{ASPECTS, Bars};

type Entry = MenuEntry<ControlAction>;

pub(super) fn menu(cx: &MenuCx<'_>) -> Option<ControlMenu> {
    if cx.kind != MediaKind::Video {
        return None;
    }
    let shape = cx.shape;
    let value = |name: &str| cx.now.watched.get(name).map_or("", String::as_str);
    let plain = |command: &'static str, title: String| with_key(ControlAction::new(command), title);
    let is_cut = shape.bars() != Bars::Whole;
    let bars = plain("playback.crop_bars", t!("film-cut-bars")).checked(is_cut);

    let aspect = shape.aspect();
    let entry = |word: &str, title: String, index: Option<usize>| {
        let action = ControlAction::with("playback.aspect", word);
        MenuEntry::item(action, title).checked(aspect == index)
    };
    let own = entry("file", t!("film-aspect-file"), None);
    let others = ASPECTS.iter().enumerate();
    let others = others.map(|(index, (word, _))| entry(word, (*word).to_owned(), Some(index)));
    let aspects = MenuEntry::SubMenu {
        title: t!("film-aspect"),
        entries: [own].into_iter().chain(others).collect(),
    };

    let deinterlace = value("deinterlace");
    let lines = [
        ("off", "no", t!("playback-off")),
        ("auto", "auto", t!("film-automatic")),
        ("on", "yes", t!("film-on")),
    ];
    let lines = lines.into_iter().map(|(word, now, title)| {
        let action = ControlAction::with("playback.deinterlace", word);
        MenuEntry::item(action, title).checked(deinterlace == now)
    });
    let lines = MenuEntry::SubMenu {
        title: t!("cmd-playback-deinterlace"),
        entries: lines.collect(),
    };

    let is_hardware = !matches!(value("hwdec"), "" | "no");
    let hardware = plain(
        "playback.hardware_decoding",
        t!("cmd-playback-hardware-decoding"),
    );
    Some(ControlMenu {
        slider: None,
        title: t!("film-picture"),
        text: t!("film-picture"),
        icon: Some(icon::IMAGE),
        entries: vec![
            bars,
            aspects,
            plain("playback.turn_left", t!("film-turn-left")),
            plain("playback.turn_right", t!("film-turn-right")),
            plain("playback.mirror", t!("film-mirror")),
            MenuEntry::Line,
            colours(cx),
            lines,
            hardware.checked(is_hardware),
            MenuEntry::Line,
            plain("playback.save_frame", t!("cmd-playback-save-frame")),
            plain("playback.copy_frame", t!("cmd-playback-copy-frame")),
        ],
    })
}

fn colours(cx: &MenuCx<'_>) -> Entry {
    let step = |part: &str, by: i32, title: String| {
        let action = ControlAction::with("playback.adjust", format!("{part} {by}"));
        MenuEntry::item(action, title)
    };
    let is_usual = cx.shape.adjusted() == Default::default();
    MenuEntry::SubMenu {
        title: t!("film-colours"),
        entries: vec![
            step("brightness", 1, t!("film-brighter")),
            step("brightness", -1, t!("film-darker")),
            step("contrast", 1, t!("film-more-contrast")),
            step("contrast", -1, t!("film-less-contrast")),
            step("saturation", 1, t!("film-more-colour")),
            step("saturation", -1, t!("film-less-colour")),
            step("gamma", 1, t!("film-lighter-shadows")),
            step("gamma", -1, t!("film-darker-shadows")),
            MenuEntry::Line,
            MenuEntry::item(
                ControlAction::with("playback.adjust", "usual"),
                t!("film-usual-colours"),
            )
            .checked(is_usual),
        ],
    }
}
