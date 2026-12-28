//! Graphics chip, memory and threads.

use super::*;

pub(super) const ROWS: &[Setting] = &[
    choice(
        "performance.gpu",
        "automatic",
        &["automatic", "low_power", "fastest"],
    )
    .applies(Applies::Restart),
    stops(
        "performance.memory_mb",
        0.0,
        &[0.0, 128.0, 256.0, 512.0, 1024.0, 2048.0, 4096.0],
        Unit::Megabytes,
    ),
    stops(
        "performance.gpu_memory_mb",
        0.0,
        &[0.0, 128.0, 256.0, 512.0, 1024.0, 2048.0],
        Unit::Megabytes,
    ),
    slider("performance.threads", 0.0, [0.0, 16.0], 1.0, Unit::None).applies(Applies::Restart),
    slider("performance.video_thumbs", 2.0, [1.0, 4.0], 1.0, Unit::None),
    toggle("performance.battery", true),
    choice(
        "performance.thumbs_ahead_power",
        "mains",
        &["mains", "battery"],
    )
    .wired(),
];
