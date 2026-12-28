//! The picture of a film: saved frames, black bars, shape, turns and the decoder.

use fm_config::Settings;

use super::once;
use crate::commands::media::clip;
use crate::commands::{CommandDef, Contexts, not_yet};

/// Properties of mpv whose value `Playback::watched` has.
pub(super) const WATCHED: &[&str] = &[];

/// Properties of mpv that follow the settings.
pub(super) fn properties(settings: &Settings) -> Vec<(&'static str, String)> {
    let decoder = if settings.playback.hardware_decoding {
        "auto-copy"
    } else {
        "no"
    };
    let deinterlace = match settings.text("playback.deinterlace").as_str() {
        "auto" => "auto",
        "on" => "yes",
        _ => "no",
    };
    let megabytes = |key| format!("{}MiB", settings.number(key));
    vec![
        ("hwdec", decoder.into()),
        ("deinterlace", deinterlace.into()),
        ("demuxer-max-bytes", megabytes("video.network_cache_mb")),
        ("demuxer-max-back-bytes", megabytes("video.network_back_mb")),
    ]
}

pub(super) const COMMANDS: &[CommandDef] = &[
    // With `plain` without subtitles.
    not_yet("playback.save_frame", Contexts::PLAYBACK),
    once("playback.copy_frame", clip::copy_film_frame),
    not_yet("playback.crop_bars", Contexts::PLAYBACK),
    not_yet("playback.aspect", Contexts::PLAYBACK),
    not_yet("playback.deinterlace", Contexts::PLAYBACK),
    not_yet("playback.hardware_decoding", Contexts::PLAYBACK),
    not_yet("playback.turn_right", Contexts::PLAYBACK),
    not_yet("playback.turn_left", Contexts::PLAYBACK),
    not_yet("playback.mirror", Contexts::PLAYBACK),
    not_yet("playback.adjust", Contexts::PLAYBACK),
];
