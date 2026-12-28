//! What is remembered.

use super::*;

pub(super) const ROWS: &[Setting] = &[
    toggle("general.history", true).wired(),
    stops(
        "privacy.history_days",
        0.0,
        &[0.0, 1.0, 30.0, 90.0],
        Unit::Days,
    )
    .needs("general.history"),
    toggle("privacy.clear_at_end", false).needs("general.history"),
    list("privacy.private_folders", 50, true),
    toggle("privacy.system_recent", false),
    toggle("privacy.log_names", false),
];
