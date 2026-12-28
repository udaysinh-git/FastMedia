//! The grid, its cells and its thumbnails.

use super::*;

pub(super) const ROWS: &[Setting] = &[
    choice("browser.view", "grid", &["grid", "list"])
        .look(Look::Segments)
        .group("browser-view")
        .store(Store::State)
        .per_place(),
    stops(
        "browser.size",
        160.0,
        &[96.0, 128.0, 160.0, 208.0, 256.0, 320.0],
        Unit::Pixels,
    )
    .store(Store::State)
    .per_place()
    .wired(),
    choice("browser.cell", "whole", &["whole", "square"])
        .look(Look::Segments)
        .wired(),
    choice(
        "browser.sort",
        "name",
        &["name", "modified", "size", "kind", "dimensions"],
    )
    .store(Store::State)
    .per_place()
    .wired(),
    toggle("browser.descending", false)
        .store(Store::State)
        .per_place()
        .wired(),
    choice(
        "browser.group",
        "none",
        &["none", "day", "month", "kind", "letter", "size"],
    )
    .store(Store::State)
    .per_place(),
    toggle("browser.folders_first", true)
        .store(Store::State)
        .per_place()
        .wired(),
    toggle("browser.hidden", false)
        .store(Store::State)
        .per_place()
        .wired(),
    toggle("browser.remember_folders", true),
    toggle("browser.thumbs_pictures", true)
        .group("browser-thumbnails")
        .wired(),
    toggle("browser.thumbs_video", true).wired(),
    toggle("browser.thumbs_audio", true).wired(),
    toggle("browser.thumbs_models", true).wired(),
    toggle("browser.thumbs_documents", true).wired(),
    choice(
        "browser.folder_thumbnails",
        "composed",
        &["off", "cover", "composed"],
    )
    .wired(),
    toggle("browser.folder_thumbnails_remote", true)
        .wired()
        .needs("browser.folder_thumbnails"),
    slider(
        "browser.video_frame_at",
        10.0,
        [0.0, 50.0],
        5.0,
        Unit::Percent,
    )
    .applies(Applies::NewThumbnails)
    .wired(),
    choice("browser.thumbs_ahead", "near", &["off", "near", "places"]).wired(),
    list("browser.thumbs_ahead_folders", 100, true)
        .wired()
        .needs("browser.thumbs_ahead"),
    toggle("browser.exact_thumbs", false)
        .applies(Applies::NewThumbnails)
        .wired(),
    toggle("browser.names", true).group("browser-cells").wired(),
    toggle("browser.extensions", true).wired(),
    choice(
        "browser.details",
        "auto",
        &["auto", "date", "size", "dimensions", "none"],
    )
    .wired(),
    toggle("browser.badges", true).wired(),
    toggle("browser.ratings", true),
    toggle("browser.folder_counts", true).wired(),
    toggle("browser.hover_card", true).wired(),
    choice("browser.hover_scrub", "local", &["local", "always", "off"]),
    choice("browser.open_with", "double", &["double", "single"])
        .look(Look::Segments)
        .group("browser-behaviour")
        .wired(),
    toggle("browser.watch", true).wired(),
    toggle("browser.tree_follows", true),
    choice("browser.other_files", "system", &["system", "ignore"]).wired(),
    choice(
        "browser.raw_jpeg",
        "together",
        &["together", "apart", "hide_raw"],
    ),
];
