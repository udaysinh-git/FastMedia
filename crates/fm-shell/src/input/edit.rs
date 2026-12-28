//! Changes to the keys of the user. They are kept as the difference from the default keys: a line
//! that says the same as the defaults is left out.

use fm_config::{KeyBinding, Keys};

use super::Chord;
use super::keymap::{CONTEXTS, Keymap, Line};
use crate::commands::{Command, Contexts};

/// They do nothing at an end or without something to do, so another command can stand behind them
/// on the same key.
const CAN_PASS: [&str; 5] = [
    "view.pan",
    "view.pan_page",
    "window.back",
    "browse.dismiss",
    "browse.look",
];
/// Only one of these is on screen at a time.
const KINDS: Contexts = Contexts::MODEL
    .union(Contexts::PLAYBACK)
    .union(Contexts::DOCUMENT)
    .union(Contexts::IMAGE);

/// The key runs these commands there from now on, and nothing when there are none.
pub(crate) fn put(keys: &mut Keys, context: Contexts, chord: Chord, commands: Vec<String>) {
    let Some(name) = context_name(context) else {
        return;
    };
    forget(keys, name, chord);
    let standard = Keymap::standard();
    let mut lines = standard.lines();
    let default = lines.find(|line| line.context == context && line.chord == chord);
    let default = default.as_ref().map(texts).unwrap_or_default();
    if commands != default {
        keys.bindings.push(KeyBinding {
            context: name.to_owned(),
            key: chord.to_string(),
            commands,
            line: 0,
        });
    }
}

/// Takes one command away from a key.
pub(crate) fn take(keys: &mut Keys, line: &Line<'_>, command: &Command) {
    let gone = command.to_string();
    let mut commands = texts(line);
    commands.retain(|text| *text != gone);
    put(keys, line.context, line.chord, commands);
}

/// Brings back the default keys of a command.
pub(crate) fn reset(keys: &mut Keys, map: &Keymap, context: Contexts, command: &Command) {
    let Some(name) = context_name(context) else {
        return;
    };
    let has = |line: &Line<'_>| {
        let mut commands = line.commands.iter();
        line.context == context && commands.any(|bound| bound.command == *command)
    };
    let standard = Keymap::standard();
    let now = map.lines().filter(has).filter(|line| line.is_own);
    let before = standard.lines().filter(has);
    let chords: Vec<_> = now.chain(before).map(|line| line.chord).collect();
    for chord in chords {
        forget(keys, name, chord);
    }
}

/// A line of `keys.toml` that does nothing, because the program does not know what it names.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Lost {
    pub context: String,
    pub key: String,
    /// `None` when the whole line is lost, and not only one of its commands.
    pub command: Option<String>,
}

pub(crate) fn lost(keys: &Keys) -> Vec<Lost> {
    let mut lost = Vec::new();
    for KeyBinding {
        context,
        key,
        commands,
        ..
    } in &keys.bindings
    {
        let mut add = |command| {
            lost.push(Lost {
                context: context.clone(),
                key: key.clone(),
                command,
            });
        };
        let is_known = CONTEXTS.iter().any(|(name, _)| name == context);
        if !is_known || key.parse::<Chord>().is_err() {
            add(None);
            continue;
        }
        for command in commands {
            if crate::commands::parse(command).is_none() {
                add(Some(command.clone()));
            }
        }
    }
    lost
}

/// Takes it out of the file. The other commands of the line stay.
pub(crate) fn drop_lost(keys: &mut Keys, lost: &Lost) {
    keys.bindings.retain_mut(|binding| {
        if binding.context != lost.context || binding.key != lost.key {
            return true;
        }
        let Some(command) = &lost.command else {
            return false;
        };
        binding.commands.retain(|one| one != command);
        // Without a command the line would take the key away.
        !binding.commands.is_empty()
    });
}

fn forget(keys: &mut Keys, context: &str, chord: Chord) {
    keys.bindings
        .retain(|binding| binding.context != context || binding.key.parse() != Ok(chord));
}

pub(crate) fn texts(line: &Line<'_>) -> Vec<String> {
    let commands = line.commands.iter();
    commands.map(|bound| bound.command.to_string()).collect()
}

/// As `keys.toml` writes it.
pub(crate) fn context_name(context: Contexts) -> Option<&'static str> {
    let mut all = CONTEXTS.iter();
    all.find(|(_, one)| *one == context).map(|(name, _)| *name)
}

/// The first counts before the second.
pub(crate) fn is_before(first: Contexts, second: Contexts) -> bool {
    let place = |context| CONTEXTS.iter().position(|(_, one)| *one == context);
    place(first) < place(second)
}

/// Whether both can be on screen at once, so that one of them hides a key of the other.
pub(crate) fn can_meet(first: Contexts, second: Contexts) -> bool {
    let both = first | second;
    if first == second || both.contains(Contexts::EVERYWHERE) {
        return true;
    }
    let is_kind = |context: Contexts| KINDS.contains(context);
    !both.contains(Contexts::BROWSER) && !(is_kind(first) && is_kind(second))
}

/// Both on one key, in the order in which both have a chance. `None` when the first would always
/// be the only one.
pub(crate) fn both(now: &[String], new: &str) -> Option<Vec<String>> {
    let passes = |text: &str| {
        let name = text.split(' ').next().unwrap_or_default();
        CAN_PASS.contains(&name)
    };
    let mut list = now.to_vec();
    if now.iter().all(|text| passes(text)) {
        list.push(new.to_owned());
    } else if passes(new) {
        list.insert(0, new.to_owned());
    } else {
        return None;
    }
    Some(list)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chord(text: &str) -> Chord {
        text.parse().unwrap()
    }

    fn command(text: &str) -> Command {
        crate::commands::parse(text).unwrap()
    }

    fn runs(keys: &Keys, contexts: Contexts, key: &str) -> Vec<String> {
        let (map, problems) = Keymap::with_user(keys);
        assert!(problems.is_empty(), "{problems:?}");
        let found = map.find(contexts, &[chord(key)]);
        found
            .iter()
            .map(|bound| bound.command.to_string())
            .collect()
    }

    #[test]
    fn only_differences_are_kept() {
        let mut keys = Keys::default();
        let everywhere = Contexts::EVERYWHERE;
        put(
            &mut keys,
            everywhere,
            chord("F9"),
            vec!["app.settings".into()],
        );
        assert_eq!(runs(&keys, everywhere, "F9"), ["app.settings"]);
        put(&mut keys, everywhere, chord("Ctrl+K"), Vec::new());
        assert_eq!(runs(&keys, everywhere, "Ctrl+K"), [""; 0]);
        assert_eq!(keys.bindings.len(), 2);
        // As before, so there is nothing to write.
        put(
            &mut keys,
            everywhere,
            chord("Ctrl+K"),
            vec!["app.palette".into()],
        );
        put(&mut keys, everywhere, chord("F9"), Vec::new());
        assert_eq!(keys, Keys::default());
    }

    #[test]
    fn a_command_gets_its_keys_back() {
        let everywhere = Contexts::EVERYWHERE;
        let mut keys = Keys::default();
        put(
            &mut keys,
            everywhere,
            chord("F9"),
            vec!["app.palette".into()],
        );
        let map = Keymap::with_user(&keys).0;
        let line = map.lines().find(|line| line.chord == chord("Ctrl+K"));
        take(&mut keys, &line.unwrap(), &command("app.palette"));
        put(
            &mut keys,
            everywhere,
            chord("F8"),
            vec!["app.settings".into()],
        );
        let map = Keymap::with_user(&keys).0;
        reset(&mut keys, &map, everywhere, &command("app.palette"));
        assert_eq!(runs(&keys, everywhere, "Ctrl+K"), ["app.palette"]);
        assert_eq!(runs(&keys, everywhere, "F9"), [""; 0]);
        assert_eq!(runs(&keys, everywhere, "F8"), ["app.settings"]);
    }

    #[test]
    fn lines_that_nobody_knows_can_go() {
        let text = "[viewer]\nF8 = [\"nav.next\", \"nav.nowhere\"]\nF9 = \"nav.nowhere\"\n\
                    \"Hyper+Q\" = \"nav.next\"\n[attic]\nF8 = \"nav.next\"\n";
        let mut keys = Keys::parse("keys.toml", text).0;
        let all = lost(&keys);
        let seen: Vec<_> = all
            .iter()
            .map(|lost| (&*lost.context, &*lost.key, lost.command.as_deref()))
            .collect();
        let nowhere = Some("nav.nowhere");
        assert_eq!(
            seen,
            [
                ("viewer", "F8", nowhere),
                ("viewer", "F9", nowhere),
                ("viewer", "Hyper+Q", None),
                ("attic", "F8", None),
            ]
        );
        for one in &all {
            drop_lost(&mut keys, one);
        }
        assert_eq!(lost(&keys), []);
        assert_eq!(keys.bindings.len(), 1);
        assert_eq!(keys.bindings[0].commands, ["nav.next"]);
    }

    #[test]
    fn two_commands_share_a_key_when_the_first_can_pass() {
        let now = ["view.pan right".to_owned()];
        let list = both(&now, "nav.next");
        assert_eq!(list, Some(vec!["view.pan right".into(), "nav.next".into()]));
        let now = ["nav.next".to_owned()];
        assert_eq!(both(&now, "view.info"), None);
        assert_eq!(both(&now, "window.back").map(|list| list.len()), Some(2));
        assert!(can_meet(Contexts::IMAGE, Contexts::VIEWER));
        assert!(!can_meet(Contexts::IMAGE, Contexts::PLAYBACK));
        assert!(!can_meet(Contexts::VIEWER, Contexts::BROWSER));
        assert!(is_before(Contexts::IMAGE, Contexts::VIEWER));
    }
}
