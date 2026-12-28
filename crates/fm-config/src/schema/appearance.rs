//! Theme, colours and sizes of the interface.

use super::*;

pub(super) const ROWS: &[Setting] = &[
    choice("appearance.theme", "system", &["system", "dark", "light"])
        .look(Look::Segments)
        .wired(),
    choice("appearance.contrast", "system", &["system", "on", "off"]).wired(),
    choice(
        "appearance.accent",
        "yellow",
        &["yellow", "blue", "green", "orange", "grey"],
    )
    .look(Look::Swatches)
    .wired(),
    slider("appearance.ui_scale", 1.0, [0.75, 2.0], 0.05, Unit::Factor).wired(),
    choice("appearance.density", "regular", &["regular", "touch"])
        .look(Look::Segments)
        .wired(),
    choice(
        "appearance.canvas",
        "theme",
        &["theme", "black", "dark", "mid_grey", "light", "white"],
    )
    .look(Look::Swatches)
    .wired(),
    choice(
        "appearance.canvas_full_screen",
        "black",
        &[
            "window", "theme", "black", "dark", "mid_grey", "light", "white",
        ],
    )
    .look(Look::Swatches)
    .wired(),
    toggle("viewer.strip", true).wired(),
    ticks(
        "viewer.strip_items",
        &["folder", "position", "pixels", "zoom"],
    )
    .wired(),
];
