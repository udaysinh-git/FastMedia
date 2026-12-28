//! Pointer and wheel. The keys have a file of their own.

use super::*;

pub(super) const ROWS: &[Setting] = &[
    choice(
        "keys.preset",
        "fastmedia",
        &["fastmedia", "faststone", "irfanview", "mpv"],
    )
    .store(Store::Keys),
    slider(
        "input.hold_ms",
        180.0,
        [100.0, 600.0],
        20.0,
        Unit::Milliseconds,
    )
    .wired(),
    slider(
        "input.double_click_ms",
        0.0,
        [0.0, 900.0],
        100.0,
        Unit::Milliseconds,
    )
    .wired(),
    toggle("input.reverse_wheel", false).wired(),
    toggle("input.reverse_zoom", false).wired(),
    toggle("input.swipe", true).wired(),
    slider(
        "input.pan_speed",
        1200.0,
        [300.0, 4000.0],
        100.0,
        Unit::PixelsPerSecond,
    )
    .wired(),
    toggle("input.type_to_find", true).wired(),
];
