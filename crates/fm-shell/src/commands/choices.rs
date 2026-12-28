//! Arguments that make sense for a command. The palette and the list of keys show them by a title of
//! their own, `arg-<area>-<verb>-<argument>` in `locales/en/choices.ftl`. A minus at the start of an
//! argument is `less` there.

use fm_ui::text;

use super::{Command, CommandId, title_id};

/// What a command can take behind its name.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Choices {
    pub args: &'static [&'static str],
    /// Without an argument it does nothing.
    pub is_needed: bool,
    /// The palette offers them. The others are for keys only.
    pub is_listed: bool,
}

const fn listed(args: &'static [&'static str]) -> Choices {
    Choices {
        args,
        is_needed: true,
        is_listed: true,
    }
}

const fn keys_only(args: &'static [&'static str]) -> Choices {
    Choices {
        is_listed: false,
        ..listed(args)
    }
}

/// It has a meaning of its own without one.
const fn more(args: &'static [&'static str]) -> Choices {
    Choices {
        is_needed: false,
        ..keys_only(args)
    }
}

const SIDES: &[&str] = &["right", "left", "up", "down"];
/// They mean nothing without a value that only the program knows.
const HIDDEN: Choices = keys_only(&[]);

const ALL: &[(&str, Choices)] = &[
    (
        "browse.sort",
        listed(&["name", "modified", "size", "kind", "dimensions"]),
    ),
    (
        "browse.size",
        listed(&["96", "128", "160", "208", "256", "320"]),
    ),
    (
        "browse.filter_kind",
        listed(&[
            "all",
            "pictures",
            "videos",
            "audio",
            "models",
            "documents",
            "other",
        ]),
    ),
    (
        "browse.move",
        keys_only(&[
            "right",
            "left",
            "up",
            "down",
            "page_down",
            "page_up",
            "first",
            "last",
            "right extend",
            "left extend",
            "up extend",
            "down extend",
            "page_down extend",
            "page_up extend",
            "first extend",
            "last extend",
        ]),
    ),
    ("browse.cell", more(&["whole", "square"])),
    ("browse.open", more(&["aside"])),
    ("browse.dismiss", more(&[])),
    ("view.pan", keys_only(SIDES)),
    ("view.pan_page", keys_only(SIDES)),
    ("view.pin_panel", listed(&["filmstrip", "tools", "info"])),
    ("view.compare_replace", keys_only(&["next", "previous"])),
    ("view.zoom_to", HIDDEN),
    ("view.slideshow_seconds", listed(&["1", "-1"])),
    ("model.turn", keys_only(SIDES)),
    ("model.pan", keys_only(SIDES)),
    (
        "model.view",
        listed(&["front", "back", "right", "left", "top", "bottom"]),
    ),
    ("model.light", more(&["1", "-1"])),
    (
        "playback.seek",
        listed(&["short", "-short", "long", "-long"]),
    ),
    ("playback.seek_exact", keys_only(&["1", "-1", "5", "-5"])),
    ("playback.volume", listed(&["step", "-step"])),
    ("playback.audio_delay", listed(&["0.1", "-0.1"])),
    ("playback.subtitle_delay", listed(&["0.1", "-0.1"])),
    ("playback.subtitle_scale", listed(&["0.1", "-0.1"])),
    ("playback.subtitle_position", listed(&["1", "-1"])),
    ("playback.subtitle_line", listed(&["1", "-1"])),
    ("playback.subtitle_shift", listed(&["1", "-1"])),
    ("playback.save_frame", more(&["plain"])),
    ("playback.subtitle_look", HIDDEN),
    ("playback.set_subtitle", HIDDEN),
    ("playback.set_subtitle_delay", HIDDEN),
    ("playback.set_audio", HIDDEN),
    ("playback.set_device", HIDDEN),
    ("playback.set_volume", HIDDEN),
    ("playback.set_speed", HIDDEN),
    ("playback.seek_to", HIDDEN),
    ("playback.scrub_to", HIDDEN),
    ("image.set_speed", HIDDEN),
    ("image.show_frame", HIDDEN),
    ("image.exposure", keys_only(&["1", "-1"])),
    ("files.rate", listed(&["1", "2", "3", "4", "5", "0"])),
    ("files.rename_to", HIDDEN),
    ("nav.go_to", HIDDEN),
    ("places.open", HIDDEN),
];

/// `None` for a command that takes no argument, or whose argument is not known here.
pub(crate) fn of(name: &str) -> Option<Choices> {
    let mut all = ALL.iter();
    all.find(|(known, _)| *known == name)
        .map(|(_, choices)| *choices)
}

pub(crate) fn with(name: &'static str, arg: &str) -> Command {
    Command {
        id: CommandId(name),
        arg: Some(arg.into()),
    }
}

fn arg_id(command: &Command, arg: &str) -> String {
    let arg = match arg.strip_prefix('-') {
        Some(rest) => format!("less-{rest}"),
        None => arg.to_owned(),
    };
    let name = command.id.0.replace(['.', '_'], "-");
    format!("arg-{name}-{}", arg.replace(['.', '_', ' '], "-"))
}

/// What the command does, with its argument, as the user reads it.
pub(crate) fn title(command: &Command) -> String {
    let title = || text::format(&title_id(command.id.0), &[]);
    match command.arg.as_deref() {
        None => title(),
        Some(arg) => {
            let own = text::lookup(&arg_id(command, arg), &[]);
            own.unwrap_or_else(|| format!("{}: {arg}", title()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands;

    #[test]
    fn every_choice_has_a_title_and_a_command() {
        for (name, choices) in ALL {
            // Those of films and models can be left out of a build.
            let Some(def) = commands::find(name) else {
                continue;
            };
            for arg in choices.args {
                let command = with(def.name, arg);
                let id = arg_id(&command, arg);
                assert!(text::lookup(&id, &[]).is_some(), "{id} has no text");
            }
        }
    }
}
