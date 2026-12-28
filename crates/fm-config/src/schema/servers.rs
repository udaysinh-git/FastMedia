//! Connections, and what is fetched and kept.

use super::*;

pub(super) const ROWS: &[Setting] = &[
    toggle("remote.reconnect", true)
        .group("servers-connection")
        .wired(),
    stops(
        "remote.idle_disconnect_minutes",
        5.0,
        &[0.0, 1.0, 5.0, 15.0],
        Unit::Minutes,
    )
    .wired(),
    number(
        "remote.connect_seconds",
        10.0,
        [3.0, 60.0],
        1.0,
        Unit::Seconds,
    )
    .applies(Applies::NewConnection)
    .wired(),
    number(
        "remote.answer_seconds",
        20.0,
        [5.0, 120.0],
        5.0,
        Unit::Seconds,
    )
    .applies(Applies::NewConnection)
    .wired(),
    toggle("remote.find_servers", true).wired(),
    toggle("remote.warn_plain_http", true).wired(),
    toggle("remote.use_ssh_agent", true)
        .applies(Applies::NewConnection)
        .wired(),
    toggle("remote.use_ssh_config", true)
        .applies(Applies::NewConnection)
        .wired(),
    toggle("remote.known_hosts", true)
        .applies(Applies::NewConnection)
        .wired(),
    file("remote.rclone_path")
        .applies(Applies::NewConnection)
        .wired(),
    stops(
        "cache.originals_limit_mb",
        5120.0,
        &[
            0.0, 500.0, 1024.0, 2048.0, 5120.0, 10240.0, 20480.0, 51200.0, 102400.0, 204800.0,
        ],
        Unit::Megabytes,
    )
    .group("servers-kept")
    .wired(),
    toggle("cache.keep_listings", true).wired(),
    toggle("remote.server_previews", true)
        .group("servers-previews")
        .wired(),
    choice(
        "remote.thumbs_without_server",
        "embedded_and_small",
        &["embedded", "embedded_and_small", "all", "off"],
    )
    .wired(),
    slider("remote.thumb_mb", 8.0, [1.0, 100.0], 1.0, Unit::Megabytes).wired(),
    choice(
        "remote.video_thumbs",
        "server",
        &["server", "always", "off"],
    ),
    number(
        "remote.read_ahead_pictures",
        2.0,
        [0.0, 10.0],
        1.0,
        Unit::None,
    )
    .wired(),
    stops(
        "video.network_cache_mb",
        150.0,
        &[64.0, 150.0, 300.0, 500.0],
        Unit::Megabytes,
    )
    .group("servers-films")
    .applies(Applies::NextFile)
    .wired(),
    stops(
        "video.network_back_mb",
        50.0,
        &[0.0, 50.0, 120.0],
        Unit::Megabytes,
    )
    .applies(Applies::NextFile)
    .wired(),
    stops(
        "video.network_retry_minutes",
        2.0,
        &[0.0, 2.0, 10.0],
        Unit::Minutes,
    )
    .wired(),
];
