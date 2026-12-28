//! What moves, and how fast.

use super::*;

pub(super) const ROWS: &[Setting] = &[
    choice(
        "appearance.motion",
        "system",
        &["system", "on", "reduced", "off"],
    )
    .wired(),
    slider(
        "appearance.motion_speed",
        1.0,
        [0.5, 2.0],
        0.25,
        Unit::Times,
    )
    .wired(),
    choice(
        "animation.open_close",
        "always",
        &["always", "mouse", "never"],
    ),
    toggle("animation.zoom", true),
    toggle("animation.panels", true),
    toggle("animation.scroll", true),
    toggle("viewer.drag_to_close", false).wired(),
];
