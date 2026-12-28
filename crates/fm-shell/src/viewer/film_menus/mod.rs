//! The controller of a film or a song, with one file for each of its menus.

use fm_config::Repeat;
use fm_core::MediaKind;
use fm_core::tune;
use fm_ui::controller::{
    self, Control, ControlAction, ControlMenu, ControlSlider, ControllerModel, Track as Line,
};
use fm_ui::theme::icon;
use fm_ui::timeline::TimelineModel;
use fm_ui::widgets::MenuEntry;
use fm_ui::{t, text};
use fm_video::{Playback, Track, TrackKind};

use super::controls::button;
use super::film_picture::Shape;

mod languages;
mod marks;
mod picture;
mod sound;
mod subtitles;

const SPEEDS: [f32; 8] = [0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 3.0];

/// What the settings say about the end of a song.
#[derive(Clone, Copy, Default)]
pub(super) struct Turns {
    pub repeat: Repeat,
    pub shuffle: bool,
}

/// What a menu shows. `None` in place of a menu leaves its button out.
#[derive(Clone, Copy)]
pub(super) struct MenuCx<'a> {
    pub turns: Turns,
    pub now: &'a Playback,
    pub kind: MediaKind,
    pub shape: &'a Shape,
}

/// `1.0`, `1.25`
pub(super) fn speed_text(speed: f32) -> String {
    let text = format!("{speed:.2}");
    text.strip_suffix('0').unwrap_or(&text).to_owned()
}

pub(super) fn track_name(track: &Track) -> String {
    let language = track.language.as_deref();
    let language = language.and_then(languages::language_name);
    match (&track.title, language) {
        // Many files give the language as the title too.
        (Some(title), Some(language)) if *title != language => t!(
            "playback-track-language",
            title = title.as_str(),
            language = language
        ),
        (_, Some(language)) => language,
        (Some(title), None) => title.clone(),
        (None, None) => t!("playback-track", number = track.id.to_string()),
    }
}

/// The controller of a film or a song.
pub(super) fn model(cx: &MenuCx<'_>) -> ControllerModel {
    let now = cx.now;
    let chapters = &now.about.chapters;
    let timeline = Line {
        model: TimelineModel {
            position: now.position,
            length: now.duration.unwrap_or_default(),
            cached: now.cached.clone(),
            chapters: chapters
                .iter()
                .map(|chapter| (chapter.at, chapter.title.clone()))
                .collect(),
            loop_points: now.loop_points,
            marks: marks::ticks(cx),
            preview: None,
        },
        scrub: "playback.scrub_to",
        seek: "playback.seek_to",
        step: "playback.seek",
        notch: tune::SHORT_STEP.get() as f32,
    };
    let mut play = button(
        "playback.toggle",
        if now.is_playing() {
            icon::PAUSE_FILL
        } else {
            icon::PLAY_FILL
        },
    );
    play.large = true;
    play.title = if now.is_playing() {
        text::format("cmd-playback-pause", &[])
    } else {
        text::format("cmd-playback-play", &[])
    };
    let volume = ControlSlider {
        parts: 1.0,
        command: "playback.set_volume",
        step: "playback.volume",
        notch: tune::VOLUME_STEP.get() as f32,
        title: t!("playback-volume"),
        value: now.volume,
        range: 0.0..=tune::LARGEST_VOLUME.get() as f32,
        idle: now.muted,
    };
    let (previous, next) = match cx.kind {
        MediaKind::Audio => ("playback.previous", "playback.next"),
        _ => ("nav.previous", "nav.next"),
    };
    let mut controls = vec![
        Control::Button(button(previous, icon::SKIP_BACK)),
        Control::Button(play),
        Control::Button(button(next, icon::SKIP_FORWARD)),
        Control::Gap,
        Control::Button(button("playback.mute", controller::volume_icon(now.muted))),
        Control::Slider(volume),
        Control::Gap,
        Control::Menu(speed_menu(now.speed)),
        Control::Fill,
    ];
    let menus = [
        queue_menu,
        marks::menu,
        subtitles::menu,
        picture::menu,
        sound::menu,
    ];
    let menus = menus.into_iter().filter_map(|menu| menu(cx));
    controls.extend(menus.map(Control::Menu));
    ControllerModel {
        timeline: Some(timeline),
        controls,
    }
}

fn queue_menu(cx: &MenuCx<'_>) -> Option<ControlMenu> {
    let Turns { repeat, shuffle } = cx.turns;
    let entry = |one: Repeat, word: &str, title: String| {
        let action = ControlAction::with("playback.repeat", word);
        MenuEntry::item(action, title).checked(one == repeat)
    };
    let word = if shuffle { "off" } else { "on" };
    let action = ControlAction::with("playback.shuffle", word);
    let menu = ControlMenu {
        slider: None,
        title: t!("queue-order"),
        text: t!("cmd-playback-repeat"),
        icon: Some(icon::REPEAT),
        entries: vec![
            entry(Repeat::Off, "off", t!("queue-repeat-off")),
            entry(Repeat::One, "one", t!("queue-repeat-one")),
            entry(Repeat::Folder, "folder", t!("queue-repeat-folder")),
            MenuEntry::Line,
            MenuEntry::item(action, t!("cmd-playback-shuffle")).checked(shuffle),
        ],
    };
    (cx.kind == MediaKind::Audio).then_some(menu)
}

fn speed_menu(speed: f32) -> ControlMenu {
    let entry = |one: f32| {
        let title = t!("playback-times", value = speed_text(one));
        let action = ControlAction::with("playback.set_speed", one);
        MenuEntry::item(action, title).checked((one - speed).abs() < 0.005)
    };
    ControlMenu {
        slider: Some(ControlSlider {
            command: "playback.set_speed",
            step: "playback.set_speed",
            notch: 0.0,
            title: t!("playback-speed"),
            value: speed,
            range: SPEEDS[0]..=SPEEDS[SPEEDS.len() - 1],
            parts: 20.0,
            idle: false,
        }),
        title: t!("playback-speed"),
        text: t!("playback-times", value = speed_text(speed)),
        icon: None,
        entries: SPEEDS.into_iter().map(entry).collect(),
    }
}

fn track_entries(
    now: &Playback,
    kind: TrackKind,
    command: &'static str,
) -> Vec<MenuEntry<ControlAction>> {
    let is_shown = kind == TrackKind::Audio || now.subtitles_shown;
    let tracks = now.about.tracks.iter().filter(|track| track.kind == kind);
    let entry = |track: &Track| {
        let action = ControlAction::with(command, track.id);
        MenuEntry::item(action, track_name(track)).checked(track.chosen && is_shown)
    };
    tracks.map(entry).collect()
}
