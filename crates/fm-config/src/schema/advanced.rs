//! Limits and libraries.

use super::*;

pub(super) const ROWS: &[Setting] = &[
    choice(
        "advanced.gpu_backend",
        "automatic",
        &["automatic", "dx12", "vulkan", "metal", "gl"],
    )
    .applies(Applies::Restart)
    .wired(),
    number(
        "advanced.decode_seconds",
        10.0,
        [5.0, 300.0],
        5.0,
        Unit::Seconds,
    )
    .applies(Applies::NextFile)
    .wired(),
    number(
        "advanced.full_megapixels",
        100.0,
        [20.0, 500.0],
        10.0,
        Unit::Megapixels,
    )
    .wired(),
    number(
        "advanced.preload_mb",
        200.0,
        [10.0, 2000.0],
        10.0,
        Unit::Megabytes,
    )
    .wired(),
    number(
        "advanced.model_mb",
        1024.0,
        [100.0, 8192.0],
        100.0,
        Unit::Megabytes,
    )
    .applies(Applies::NextFile)
    .wired(),
    number(
        "advanced.resume_seconds",
        60.0,
        [5.0, 600.0],
        5.0,
        Unit::Seconds,
    )
    .wired(),
    file("advanced.libmpv").applies(Applies::Restart).wired(),
    list("advanced.mpv_options", 50, false)
        .applies(Applies::NextFile)
        .wired(),
    choice("advanced.log_level", "info", &["warn", "info", "debug"]).wired(),
];
