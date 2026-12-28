//! Light, camera and saved views of 3D models.

use super::*;

pub(super) const ROWS: &[Setting] = &[
    choice(
        "model.light",
        "studio",
        &["studio", "daylight", "overcast", "side"],
    )
    .applies(Applies::NextFile)
    .wired(),
    choice(
        "model.shading",
        "material",
        &["material", "clay", "normals", "checker"],
    )
    .applies(Applies::NextFile)
    .wired(),
    toggle("model.shadow", true),
    toggle("model.grid", false)
        .applies(Applies::NextFile)
        .wired(),
    choice(
        "model.projection",
        "perspective",
        &["perspective", "parallel"],
    )
    .look(Look::Segments)
    .applies(Applies::NextFile)
    .wired(),
    choice("model.up_stl", "z", &["z", "y"])
        .look(Look::Segments)
        .applies(Applies::NextFile)
        .wired(),
    choice("model.up_other", "y", &["y", "z"])
        .look(Look::Segments)
        .applies(Applies::NextFile)
        .wired(),
    choice("model.unit", "ask", &["ask", "mm", "cm", "inch", "m"]).wired(),
    toggle("model.autoplay", true)
        .applies(Applies::NextFile)
        .wired(),
    toggle("model.turntable", false)
        .applies(Applies::NextFile)
        .wired(),
    number(
        "model.turntable_seconds",
        20.0,
        [1.0, 600.0],
        1.0,
        Unit::Seconds,
    )
    .wired(),
    choice("model.drag", "model", &["model", "camera"])
        .look(Look::Segments)
        .wired(),
    slider("model.wheel_step", 10.0, [2.0, 30.0], 1.0, Unit::Percent).wired(),
    choice(
        "model.background",
        "canvas",
        &["canvas", "grey", "environment"],
    )
    .look(Look::Segments),
    choice("model.shot_size", "window", &["window", "4k"])
        .look(Look::Segments)
        .wired(),
    toggle("model.shot_background", true).wired(),
    number(
        "model.overhang_degrees",
        45.0,
        [0.0, 90.0],
        5.0,
        Unit::Degrees,
    ),
];
