//! Films, songs and subtitles.

use super::*;

pub(super) const ROWS: &[Setting] = &[
    toggle("playback.hardware_decoding", true)
        .group("playback-picture")
        .wired(),
    toggle("playback.films_on_gpu", true)
        .applies(Applies::NextFile)
        .wired(),
    toggle("playback.hdr_on_gpu", false)
        .needs("playback.films_on_gpu")
        .applies(Applies::NextFile)
        .wired(),
    choice(
        "playback.largest_picture",
        "1080p",
        &["1080p", "1440p", "2160p", "window"],
    )
    .wired(),
    choice("playback.deinterlace", "off", &["off", "auto", "on"])
        .look(Look::Segments)
        .wired(),
    choice(
        "playback.crop_bars",
        "manual",
        &["manual", "automatic", "off"],
    )
    .wired(),
    choice(
        "playback.tone_mapping",
        "automatic",
        &["automatic", "soft", "clip"],
    )
    .look(Look::Segments),
    choice("playback.adjust", "per_file", &["per_file", "for_all"]).look(Look::Segments),
    choice(
        "playback.click",
        "controller",
        &["controller", "pause", "nothing"],
    ),
    number(
        "playback.mini_width",
        480.0,
        [240.0, 1920.0],
        20.0,
        Unit::Pixels,
    ),
    toggle("playback.autoplay", true)
        .group("playback-ends")
        .applies(Applies::NextFile)
        .wired(),
    choice("playback.when_paging", "play", &["play", "paused", "muted"])
        .look(Look::Segments)
        .applies(Applies::NextFile)
        .wired(),
    toggle("playback.resume", true)
        .applies(Applies::NextFile)
        .wired(),
    choice(
        "playback.at_end",
        "songs_go_on",
        &[
            "songs_go_on",
            "next_same_kind",
            "stop",
            "repeat_file",
            "repeat_folder",
        ],
    )
    .wired(),
    choice("playback.repeat", "off", &["off", "one", "folder"])
        .look(Look::Segments)
        .wired(),
    toggle("playback.shuffle", false).wired(),
    number(
        "playback.up_next_seconds",
        10.0,
        [0.0, 120.0],
        5.0,
        Unit::Seconds,
    ),
    number(
        "playback.skip_seconds",
        85.0,
        [5.0, 600.0],
        5.0,
        Unit::Seconds,
    ),
    toggle("playback.keep_music", true).wired(),
    choice("audio.open_in", "bar", &["bar", "viewer"]).look(Look::Segments),
    toggle("playback.awake", true),
    toggle("playback.remember_volume", true)
        .group("playback-sound")
        .wired(),
    slider(
        "playback.start_volume",
        100.0,
        [0.0, 100.0],
        5.0,
        Unit::Percent,
    )
    .applies(Applies::Restart)
    .wired(),
    stops(
        "playback.largest_volume",
        130.0,
        &[100.0, 130.0, 150.0, 200.0],
        Unit::Percent,
    )
    .wired(),
    choice("playback.loudness", "off", &["off", "track", "album"]).wired(),
    text("playback.equalizer", "flat"),
    toggle("playback.night_mode", false),
    toggle("playback.skip_silence", false),
    text("playback.device", "auto").wired(),
    toggle("playback.exclusive", false)
        .applies(Applies::NextFile)
        .wired(),
    number("playback.short_step", 5.0, [1.0, 60.0], 1.0, Unit::Seconds)
        .group("playback-controls")
        .wired(),
    number("playback.long_step", 60.0, [5.0, 600.0], 5.0, Unit::Seconds).wired(),
    number("playback.volume_step", 2.0, [1.0, 20.0], 1.0, Unit::Percent).wired(),
    choice(
        "playback.remember_speed",
        "never",
        &["never", "per_file", "always"],
    )
    .applies(Applies::NextFile)
    .wired(),
    slider(
        "playback.hide_controls",
        2.0,
        [1.0, 10.0],
        1.0,
        Unit::Seconds,
    )
    .wired(),
    choice("playback.previews", "local", &["local", "always", "off"]),
    toggle("playback.media_keys", true).wired(),
    list("playback.audio_languages", 9, false)
        .group("playback-subtitles")
        .applies(Applies::NextFile)
        .wired(),
    list("subtitles.languages", 9, false)
        .applies(Applies::NextFile)
        .wired(),
    choice("subtitles.show", "auto", &["auto", "always", "forced_only"])
        .applies(Applies::NextFile)
        .wired(),
    choice("subtitles.search", "exact", &["exact", "fuzzy", "off"])
        .applies(Applies::NextFile)
        .wired(),
    slider("subtitles.scale", 1.0, [0.5, 3.0], 0.05, Unit::Factor).wired(),
    text("subtitles.font", "").wired(),
    choice(
        "subtitles.color",
        "",
        &["", "#ffff00", "#c0c0c0", "#00ffff", "#00ff00"],
    )
    .look(Look::Swatches)
    .wired(),
    toggle("subtitles.box", false).wired(),
    slider(
        "subtitles.position",
        100.0,
        [0.0, 100.0],
        5.0,
        Unit::Percent,
    )
    .wired(),
    toggle("subtitles.override_styled", false).wired(),
    folder("playback.frame_folder")
        .group("playback-frames")
        .wired(),
    choice("playback.frame_format", "png", &["png", "jpg"])
        .look(Look::Segments)
        .wired(),
];
