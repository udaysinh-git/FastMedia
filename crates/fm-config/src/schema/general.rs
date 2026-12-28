//! Start, windows and language.

use super::*;

pub(super) const ROWS: &[Setting] = &[
    place(
        "browser.start",
        "start_view",
        &["start_view", "last_folder"],
        false,
    )
    .applies(Applies::Restart)
    .wired(),
    choice(
        "general.open_files_in",
        "automatic",
        &["automatic", "new_window", "same_window"],
    )
    .wired(),
    toggle("general.single_instance", true)
        .applies(Applies::Restart)
        .wired(),
    toggle("general.remember_windows", true)
        .applies(Applies::Restart)
        .wired(),
    choice("general.language", "system", &["system"]),
    choice("general.dates", "iso", &["system", "iso"]).wired(),
    toggle("general.check_updates", false),
    toggle("general.tips", true),
];
