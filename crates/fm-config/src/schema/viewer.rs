//! Fit, zoom, the ends of a folder and slideshows.

use super::*;

pub(super) const ROWS: &[Setting] = &[
    choice(
        "viewer.fit",
        "shrink",
        &["actual", "shrink", "all", "fill", "width", "height"],
    )
    .wired(),
    toggle("viewer.keep_zoom", false).wired(),
    choice("viewer.zoom_at", "pointer", &["pointer", "middle"])
        .look(Look::Segments)
        .wired(),
    slider("viewer.zoom_step", 25.0, [5.0, 100.0], 5.0, Unit::Percent).wired(),
    choice("viewer.click", "nothing", &["nothing", "actual"]).wired(),
    toggle("viewer.hold_to_zoom", true).wired(),
    toggle("viewer.wrap_at_end", true).wired(),
    choice(
        "viewer.at_folder_end",
        "wrap",
        &["wrap", "hint", "next_folder"],
    ),
    toggle("viewer.wheel_always_moves", false).wired(),
    choice(
        "viewer.preload",
        "automatic",
        &["off", "few", "automatic", "many"],
    )
    .wired(),
    choice("viewer.status", "off", &["off", "name", "full"]).wired(),
    toggle("viewer.name_on_change", true).wired(),
    toggle("viewer.edge_panels", true).wired(),
    slider(
        "viewer.edge_delay",
        80.0,
        [0.0, 500.0],
        20.0,
        Unit::Milliseconds,
    )
    .needs("viewer.edge_panels")
    .wired(),
    toggle("viewer.remember_pins", true).wired(),
    slider("viewer.hide_pointer", 2.0, [1.0, 11.0], 1.0, Unit::Seconds).wired(),
    toggle("viewer.full_screen", false),
    toggle("viewer.resize_window", false),
    number("slideshow.seconds", 5.0, [1.0, 3600.0], 1.0, Unit::Seconds)
        .group("viewer-slideshow")
        .wired(),
    choice("slideshow.order", "folder", &["folder", "random"])
        .look(Look::Segments)
        .wired(),
    toggle("slideshow.loop", true).wired(),
    stops(
        "slideshow.fade_ms",
        0.0,
        &[0.0, 200.0, 400.0, 800.0],
        Unit::Milliseconds,
    )
    .wired(),
];
