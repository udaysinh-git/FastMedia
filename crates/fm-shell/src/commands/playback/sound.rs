//! Volume, sound tracks and devices.

use fm_config::Settings;
use fm_video::Command as Order;

use super::{held, needs, once, order, say, with};
use crate::commands::{CommandDef, Contexts, not_yet};
use crate::viewer::controls::Readout;

/// Properties of mpv whose value `Playback::watched` has.
pub(super) const WATCHED: &[&str] = &[];

/// Properties of mpv that follow the settings.
pub(super) fn properties(_settings: &Settings) -> Vec<(&'static str, String)> {
    Vec::new()
}

pub(super) const COMMANDS: &[CommandDef] = &[
    held("playback.volume", |cx| {
        let done = with(cx, 2.0, Order::AddVolume);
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
    not_yet("playback.set_device", Contexts::PLAYBACK),
    // The argument is a number of minutes, or `item` for the end of this one.
    not_yet("playback.sleep_timer", Contexts::PLAYBACK),
];
