//! Comics and PDF files.

use super::*;

pub(super) const ROWS: &[Setting] = &[
    choice("documents.fit", "width", &["width", "page"]).look(Look::Segments),
    choice(
        "documents.layout",
        "single",
        &["single", "double", "scroll"],
    )
    .look(Look::Segments),
    choice("documents.direction", "ltr", &["ltr", "rtl"]).look(Look::Segments),
    toggle("documents.cover_alone", true),
    toggle("documents.crop_margins", false),
    toggle("documents.dark_page", false),
    toggle("documents.resume", true)
        .applies(Applies::NextFile)
        .wired(),
    toggle("documents.archives", true).applies(Applies::NextFile),
];
