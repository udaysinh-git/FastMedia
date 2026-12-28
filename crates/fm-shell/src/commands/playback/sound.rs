//! Volume, sound tracks and devices.

use fm_config::{SettingValue, Settings, ShowSubtitles, schema};
use fm_core::tune;
use fm_video::Command as Order;

use super::{held, needs, once, order, say, with};
use crate::commands::{CommandCx, CommandDef, Contexts, Outcome, Request, not_yet};
use crate::settings::Change;
use crate::viewer::controls::Readout;

/// Properties of mpv whose value `Playback::watched` has.
pub(super) const WATCHED: &[&str] = &["audio-device-list", "audio-device"];

/// Properties of mpv that follow the settings. The volume of the last time is no setting, see
/// `viewer/remember.rs`.
pub(super) fn properties(settings: &Settings) -> Vec<(&'static str, String)> {
    const MATCHING: &str = "subs-with-matching-audio";
    let (playback, subtitles) = (&settings.playback, &settings.subtitles);
    let mut all = vec![
        ("volume-max", tune::LARGEST_VOLUME.get().to_string()),
        ("audio-exclusive", yes(settings.is_on("playback.exclusive"))),
        (
            "replaygain",
            match settings.text("playback.loudness").as_str() {
                "off" => "no".to_owned(),
                mode => mode.to_owned(),
            },
        ),
        ("audio-device", playback.device.clone()),
        ("alang", playback.audio_languages.join(",")),
        ("slang", subtitles.languages.join(",")),
    ];
    let (matching, fallback, forced): (&[_], _, _) = match subtitles.show {
        // Without a language there is nothing to compare, and mpv takes what the film says.
        ShowSubtitles::Auto if subtitles.languages.is_empty() => (&["yes"], "default", "yes"),
        // Older versions do not know the second value and stay with the first.
        ShowSubtitles::Auto => (&["no", "forced"], "default", "yes"),
        ShowSubtitles::Always => (&["yes"], "yes", "yes"),
        ShowSubtitles::ForcedOnly => (&["yes"], "default", "always"),
    };
    all.extend(matching.iter().map(|value| (MATCHING, (*value).to_owned())));
    all.push(("subs-fallback", fallback.to_owned()));
    all.push(("subs-fallback-forced", forced.to_owned()));
    all
}

fn yes(on: bool) -> String {
    if on { "yes" } else { "no" }.to_owned()
}

/// Something that plays sound.
#[derive(Debug, Default, Eq, PartialEq)]
pub(crate) struct Device {
    /// Of mpv, also in the settings.
    pub name: String,
    /// For the user.
    pub title: String,
}

/// Reads the value of `audio-device-list`: a list in JSON whose entries have texts only.
pub(crate) fn devices(list: &str) -> Vec<Device> {
    let mut texts = Vec::new();
    let mut letters = list.chars();
    while letters.by_ref().any(|letter| letter == '"') {
        let mut text = String::new();
        while let Some(letter) = letters.next().filter(|letter| *letter != '"') {
            if letter != '\\' {
                text.push(letter);
                continue;
            }
            match letters.next() {
                Some('u') => {
                    let digits: String = letters.by_ref().take(4).collect();
                    let code = u32::from_str_radix(&digits, 16).ok();
                    text.extend(code.and_then(char::from_u32));
                }
                Some('n' | 'r' | 't' | 'b' | 'f') => text.push(' '),
                Some(other) => text.push(other),
                None => {}
            }
        }
        texts.push(text);
    }
    let mut devices: Vec<Device> = Vec::new();
    let mut texts = texts.into_iter();
    while let (Some(key), Some(value)) = (texts.next(), texts.next()) {
        match (key.as_str(), devices.last_mut()) {
            ("name", _) => devices.push(Device {
                name: value,
                title: String::new(),
            }),
            ("description", Some(device)) => device.title = value,
            _ => {}
        }
    }
    devices
}

fn set_device(cx: &mut CommandCx<'_>) -> Outcome {
    let Some(name) = cx.arg.map(str::trim).filter(|name| !name.is_empty()) else {
        return Outcome::Ignored;
    };
    let Some(setting) = schema::find("playback.device") else {
        return Outcome::Ignored;
    };
    let value = SettingValue::Text(name.to_owned());
    cx.requests
        .push(Request::Change(vec![Change { setting, value }]));
    Outcome::Done
}

pub(super) const COMMANDS: &[CommandDef] = &[
    held("playback.volume", |cx| {
        let done = with(cx, tune::VOLUME_STEP.get(), Order::AddVolume);
        say(cx, done, Readout::Volume)
    }),
    once("playback.set_volume", |cx| needs(cx, Order::SetVolume)),
    once("playback.mute", |cx| {
        let done = order(cx, Order::ToggleMute);
        say(cx, done, Readout::Volume)
    }),
    once("playback.next_audio", |cx| {
        let done = order(cx, Order::NextAudio);
        say(cx, done, Readout::Audio)
    }),
    // Tracks have numbers from 1. Zero is for no subtitles.
    once("playback.set_audio", |cx| {
        needs(cx, |id| Order::SetAudio(id as i64))
    }),
    held("playback.audio_delay", |cx| {
        with(cx, 0.1, Order::AddAudioDelay)
    }),
    not_yet("playback.sound_panel", Contexts::PLAYBACK),
    not_yet("playback.night_mode", Contexts::PLAYBACK),
    // The argument is the name that mpv gives the device.
    once("playback.set_device", set_device),
    // The argument is a number of minutes, or `item` for the end of this one.
    not_yet("playback.sleep_timer", Contexts::PLAYBACK),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_devices_of_mpv_are_read() {
        let list = r#"[{"name":"auto","description":"Autoselect device"},{"name":"wasapi/{1-2}","description":"Box \"A\", caf\u00e9"}]"#;
        let devices = devices(list);
        assert_eq!(devices.len(), 2);
        assert_eq!(devices[1].name, "wasapi/{1-2}");
        assert_eq!(devices[1].title, "Box \"A\", caf\u{e9}");
    }
}
