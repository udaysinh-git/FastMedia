//! The English texts. Written by `cargo xtask gen-text`, run it after a change in
//! `locales/en/`.

/// The files of `locales/en/`.
pub(super) const ENGLISH: &[&str] = &[
    include_str!("../../../../locales/en/app.ftl"),
    include_str!("../../../../locales/en/browse.ftl"),
    include_str!("../../../../locales/en/edit.ftl"),
    include_str!("../../../../locales/en/files.ftl"),
    include_str!("../../../../locales/en/image.ftl"),
    include_str!("../../../../locales/en/kit.ftl"),
    include_str!("../../../../locales/en/model.ftl"),
    include_str!("../../../../locales/en/nav.ftl"),
    include_str!("../../../../locales/en/places.ftl"),
    include_str!("../../../../locales/en/playback.ftl"),
    include_str!("../../../../locales/en/view.ftl"),
    include_str!("../../../../locales/en/window.ftl"),
];

/// Every id with its arguments.
#[rustfmt::skip]
pub(super) const IDS: &[(&str, &[&str])] = &[
    ("cmd-app-new-window", &[]),
    ("cmd-app-quit", &[]),
    ("cmd-window-back", &[]),
    ("cmd-window-close", &[]),
    ("cmd-window-full-screen", &[]),
    ("cmd-window-on-top", &[]),
    ("kit-counter", &["position", "total"]),
    ("kit-counter-listing", &["position", "total"]),
    ("kit-decimal-mark", &[]),
    ("kit-dimensions", &["height", "width"]),
    ("kit-dismiss", &[]),
    ("kit-size-bytes", &["count"]),
    ("kit-size-gb", &["size"]),
    ("kit-size-kb", &["size"]),
    ("kit-size-mb", &["size"]),
    ("kit-size-tb", &["size"]),
    ("menu-file", &[]),
    ("menu-go", &[]),
    ("menu-image", &[]),
    ("menu-view", &[]),
    ("menu-window", &[]),
];
