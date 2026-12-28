//! Space on the disk.

use super::*;

pub(super) const ROWS: &[Setting] = &[
    stops(
        "storage.thumbnails_mb",
        4096.0,
        &[
            100.0, 250.0, 512.0, 1024.0, 2048.0, 4096.0, 10240.0, 20480.0, 51200.0, 0.0,
        ],
        Unit::Megabytes,
    )
    .applies(Applies::Restart)
    .wired(),
    stops(
        "storage.thumbnails_days",
        0.0,
        &[0.0, 30.0, 90.0, 365.0],
        Unit::Days,
    ),
    folder("storage.folder").applies(Applies::Restart).wired(),
    stops("storage.logs_days", 7.0, &[0.0, 1.0, 7.0, 30.0], Unit::Days).applies(Applies::Restart),
];
