//! Deleting, copying and moving.

use super::*;

pub(super) const ROWS: &[Setting] = &[
    toggle("files.confirm_trash", false).wired(),
    toggle("files.confirm_remote_delete", true),
    choice("files.after_delete", "next", &["next", "previous", "grid"]),
    choice("files.drop", "system", &["system", "copy", "move", "ask"]),
    toggle("files.move_sidecars", true),
    toggle("files.quote_paths", false).wired(),
    list("files.targets", 9, true),
    list("files.external", 20, false),
    toggle("files.write_ratings", false),
    choice(
        "transfers.conflict",
        "ask",
        &["ask", "keep_both", "replace", "skip"],
    )
    .group("files-transfers")
    .wired(),
    number("transfers.max_concurrent", 2.0, [1.0, 4.0], 1.0, Unit::None),
    folder("transfers.folder").wired(),
    toggle("transfers.keep_finished", true),
    toggle("transfers.notify", true).wired(),
];
