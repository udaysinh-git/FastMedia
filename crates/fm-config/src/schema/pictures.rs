//! How pictures are drawn and saved.

use super::*;

pub(super) const ROWS: &[Setting] = &[
    choice("image.smoothing", "auto", &["auto", "smooth", "sharp"]).wired(),
    toggle("image.pixel_grid", true).wired(),
    toggle("image.pixel_values", true).wired(),
    choice("image.color_format", "hex", &["hex", "rgb", "hsl"])
        .look(Look::Segments)
        .wired(),
    choice(
        "image.transparency",
        "checkerboard",
        &["checkerboard", "black", "white", "canvas"],
    )
    .wired(),
    toggle("image.use_profiles", true)
        .applies(Applies::NextFile)
        .wired(),
    place("image.display_profile", "system", &["system", "srgb"], true),
    toggle("image.hdr", true).applies(Applies::Restart),
    choice(
        "image.raw",
        "preview",
        &["preview", "develop_at_100", "develop"],
    )
    .applies(Applies::NextFile),
    toggle("image.play_animations", true)
        .applies(Applies::NextFile)
        .wired(),
    choice("image.animation_loops", "file", &["file", "always"])
        .look(Look::Segments)
        .applies(Applies::NextFile)
        .wired(),
    toggle("image.auto_save_rotation", false)
        .group("pictures-saving")
        .wired(),
    slider("image.jpeg_quality", 92.0, [1.0, 100.0], 1.0, Unit::None).wired(),
    toggle("image.backup", true).wired(),
    toggle("image.keep_dates", false).wired(),
    toggle("image.strip_private_data", false),
];
