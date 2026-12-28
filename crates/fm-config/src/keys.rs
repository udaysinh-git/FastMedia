use std::io;

use toml_edit::{Array, Item, Value};

use crate::{Paths, file};

const FILE: &str = "keys.toml";

/// The contents of `keys.toml` as text: contexts, keys and commands. The command registry knows
/// what they mean, and `fm_shell::input::Keymap` reports names that do not exist and conflicts.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Keys {
    /// The keys of another program below those of the user.
    pub preset: Option<String>,
    /// In the order of the file.
    pub bindings: Vec<KeyBinding>,
}

/// One line such as `"Right" = "playback.seek 5"`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KeyBinding {
    /// The section, such as `image`.
    pub context: String,
    pub key: String,
    /// The first one that applies runs. Empty for `"none"`, which takes the key away.
    pub commands: Vec<String>,
    /// From 1.
    pub line: usize,
}

impl Keys {
    /// Reads the file. A missing file gives nothing. The second result has a line for the user for
    /// everything that cannot be read, and the rest still counts.
    pub fn load(paths: &Paths) -> (Self, Vec<String>) {
        match file::read(&paths.config.join(FILE)) {
            Ok(Some(text)) => Self::parse(FILE, &text),
            Ok(None) => (Self::default(), Vec::new()),
            Err(message) => (Self::default(), vec![message]),
        }
    }

    /// `name` is the name of the file in the messages.
    pub fn parse(name: &str, text: &str) -> (Self, Vec<String>) {
        let mut keys = Self::default();
        let mut messages = Vec::new();
        let document = match file::parse(name, text) {
            Ok(document) => document,
            Err(message) => return (keys, vec![message]),
        };
        for (context, item) in document.iter() {
            let line = |item: &Item| file::line(text, item.span());
            match item.as_table_like() {
                Some(table) => {
                    for (key, item) in table.iter() {
                        let line = line(item);
                        match commands(item) {
                            Some(commands) => keys.bindings.push(KeyBinding {
                                context: context.to_owned(),
                                key: key.to_owned(),
                                commands,
                                line,
                            }),
                            None => messages.push(format!(
                                "{name}, line {line}: the command of {key} has to be a text"
                            )),
                        }
                    }
                }
                None if context == "version" => {}
                None if context == "preset" && item.is_str() => {
                    keys.preset = item.as_str().map(ToOwned::to_owned);
                }
                None => messages.push(format!(
                    "{name}, line {}: {context} does not belong here",
                    line(item)
                )),
            }
        }
        (keys, messages)
    }

    /// Writes one binding of the user. No commands take the key away.
    pub fn bind(paths: &Paths, context: &str, key: &str, commands: &[&str]) -> io::Result<()> {
        file::edit(&paths.config.join(FILE), |root| {
            file::set(root, context, key, value(commands));
        })
    }

    /// Writes what differs from `old`, which is what the file has. Lines that nobody could read
    /// stay in it, and so do comments.
    pub fn save(&self, old: &Self, paths: &Paths) -> io::Result<()> {
        let is_at = |one: &KeyBinding, other: &KeyBinding| {
            one.context == other.context && one.key == other.key
        };
        file::edit(&paths.config.join(FILE), |root| {
            for binding in &old.bindings {
                if !self.bindings.iter().any(|new| is_at(new, binding)) {
                    file::remove(root, &binding.context, &binding.key);
                }
            }
            for binding in &self.bindings {
                let mut known = old.bindings.iter().filter(|old| is_at(old, binding));
                if known.any(|old| old.commands == binding.commands) {
                    continue;
                }
                let commands: Vec<_> = binding.commands.iter().map(String::as_str).collect();
                file::set(root, &binding.context, &binding.key, value(&commands));
            }
        })
    }

    /// When the file was written last.
    pub fn changed(paths: &Paths) -> Option<std::time::SystemTime> {
        let file = std::fs::metadata(paths.config.join(FILE));
        file.and_then(|file| file.modified()).ok()
    }

    /// Goes back to the binding of the preset.
    pub fn reset(paths: &Paths, context: &str, key: &str) -> io::Result<()> {
        file::edit(&paths.config.join(FILE), |root| {
            file::remove(root, context, key);
        })
    }
}

fn value(commands: &[&str]) -> Value {
    match commands {
        [] => "none".into(),
        [command] => (*command).into(),
        several => several.iter().copied().collect::<Array>().into(),
    }
}

fn commands(item: &Item) -> Option<Vec<String>> {
    if let Some(command) = item.as_str() {
        let command = command.trim();
        return Some(match command {
            "none" => Vec::new(),
            command => vec![command.to_owned()],
        });
    }
    let texts = item.as_array()?.iter();
    texts
        .map(|value| value.as_str().map(|command| command.trim().to_owned()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bindings_keep_their_order_and_line() {
        let text = "version = 1\npreset = \"mpv\"\n\n[image]\n\"x\" = \"none\"\n\
                    \"Right\" = [\"view.pan right\", \"nav.next\"]\n[viewer]\n\"Q\" = \"files.tag\"\n";
        let (keys, messages) = Keys::parse(FILE, text);
        assert_eq!(messages, [""; 0]);
        assert_eq!(keys.preset.as_deref(), Some("mpv"));
        let binding = |context: &str, key: &str, commands: &[&str], line| KeyBinding {
            context: context.into(),
            key: key.into(),
            commands: commands.iter().map(ToString::to_string).collect(),
            line,
        };
        let expected = [
            binding("image", "x", &[], 5),
            binding("image", "Right", &["view.pan right", "nav.next"], 6),
            binding("viewer", "Q", &["files.tag"], 8),
        ];
        assert_eq!(keys.bindings, expected);
    }

    #[test]
    fn a_mistake_costs_one_line_only() {
        let text = "color = 3\n[image]\n\"X\" = 4\n\"Y\" = \"edit.crop\"\n";
        let (keys, messages) = Keys::parse(FILE, text);
        assert_eq!(keys.bindings.len(), 1);
        assert_eq!(
            messages,
            [
                "keys.toml, line 1: color does not belong here",
                "keys.toml, line 3: the command of X has to be a text",
            ]
        );
        let (keys, messages) = Keys::parse(FILE, "[image\n");
        assert_eq!(keys, Keys::default());
        assert!(messages[0].starts_with("keys.toml, line 1: "));
    }

    #[test]
    fn only_the_difference_is_written() {
        let folder = tempfile::tempdir().unwrap();
        let paths = Paths {
            config: folder.path().to_owned(),
            ..Paths::default()
        };
        let text = "version = 1\n\n[image]\n# mine\n\"X\" = \"none\"\n\"Y\" = \"nav.next\"\n\
                    \"Z\" = 4\n";
        let file = folder.path().join(FILE);
        std::fs::write(&file, text).unwrap();
        let (old, _) = Keys::load(&paths);
        let mut new = old.clone();
        new.bindings.retain(|binding| binding.key != "Y");
        new.bindings.push(KeyBinding {
            context: "viewer".into(),
            key: "F9".into(),
            commands: vec!["view.info".into()],
            line: 0,
        });
        new.save(&old, &paths).unwrap();
        let written = std::fs::read_to_string(&file).unwrap();
        assert!(written.contains("# mine\n\"X\" = \"none\""), "{written}");
        assert!(written.contains("\"Z\" = 4") && !written.contains("\"Y\""));
        assert!(
            written.contains("[viewer]\nF9 = \"view.info\"")
                || written.contains("\"F9\" = \"view.info\""),
            "{written}"
        );
        old.save(&new, &paths).unwrap();
        assert_eq!(Keys::load(&paths).0.bindings.len(), 2);
    }

    #[test]
    fn a_change_survives_and_can_be_taken_back() {
        let folder = tempfile::tempdir().unwrap();
        let paths = Paths {
            config: folder.path().to_owned(),
            ..Paths::default()
        };
        Keys::bind(&paths, "image", "Ctrl+Plus", &["view.zoom_in"]).unwrap();
        Keys::bind(&paths, "image", "X", &[]).unwrap();
        Keys::bind(&paths, "image", "Right", &["view.pan right", "nav.next"]).unwrap();
        let (keys, messages) = Keys::load(&paths);
        assert_eq!(messages, [""; 0]);
        let commands: Vec<_> = keys.bindings.iter().map(|b| b.commands.len()).collect();
        assert_eq!(commands, [1, 0, 2]);
        Keys::reset(&paths, "image", "X").unwrap();
        assert_eq!(Keys::load(&paths).0.bindings.len(), 2);
    }
}
