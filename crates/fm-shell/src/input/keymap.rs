//! Which command a key or mouse gesture means in which context.

use std::fmt;
use std::sync::{Arc, OnceLock, PoisonError, RwLock};

use fm_config::Keys;

use super::chord::Chord;
use crate::commands::{self, Command, Contexts, Repeat};

const DEFAULT: &str = include_str!("default_keys.toml");

/// The sections of a key file.
pub(crate) const CONTEXTS: [(&str, Contexts); 12] = [
    ("tool", Contexts::TOOL),
    ("slideshow", Contexts::SLIDESHOW),
    ("look", Contexts::LOOK),
    ("compare", Contexts::COMPARE),
    ("model", Contexts::MODEL),
    ("panorama", Contexts::PANORAMA),
    ("playback", Contexts::PLAYBACK),
    ("document", Contexts::DOCUMENT),
    ("image", Contexts::IMAGE),
    ("viewer", Contexts::VIEWER),
    ("browser", Contexts::BROWSER),
    ("everywhere", Contexts::EVERYWHERE),
];

/// The defaults with the bindings of the user above them. Shared by all windows and replaced as a
/// whole after a change.
#[derive(Clone, Debug, Default)]
pub struct Keymap {
    /// What `user` was made from.
    keys: Keys,
    user: Vec<Entry>,
    defaults: Vec<Entry>,
}

#[derive(Clone, Debug)]
struct Entry {
    context: Contexts,
    chord: Chord,
    /// Empty when the user has taken the key away.
    commands: Vec<Bound>,
}

/// A key that does something, for the list of keys.
#[derive(Clone, Copy, Debug)]
pub struct Line<'a> {
    pub context: Contexts,
    pub chord: Chord,
    pub commands: &'a [Bound],
    /// The user has set it.
    pub is_own: bool,
}

/// The one that all windows use. `None` for the defaults.
static CURRENT: RwLock<Option<Arc<Keymap>>> = RwLock::new(None);

/// A command that exists, with what the router has to know about it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Bound {
    pub command: Command,
    pub repeat: Repeat,
}

/// A line of `keys.toml` that does not work as written.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Problem {
    pub line: usize,
    pub kind: ProblemKind,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProblemKind {
    UnknownContext(String),
    UnknownKey(String),
    UnknownCommand(String),
    /// Two lines give the same key in one context to different commands.
    Conflict {
        context: &'static str,
        key: Chord,
        /// The line that comes first in the file.
        other: usize,
        /// Which of the two lines counts. A typed letter comes before the place of its key, and
        /// otherwise the later line does.
        counts: usize,
    },
}

impl Keymap {
    /// The keys of the program without those of the user.
    pub fn standard() -> Arc<Self> {
        static STANDARD: OnceLock<Arc<Keymap>> = OnceLock::new();
        STANDARD
            .get_or_init(|| Arc::new(Self::default_with(&registered)))
            .clone()
    }

    /// The keys that count now, for buttons and menus that show them.
    pub fn current() -> Arc<Self> {
        let current = CURRENT.read().unwrap_or_else(PoisonError::into_inner);
        current.clone().unwrap_or_else(Self::standard)
    }

    /// The router of each window has to get it too.
    pub fn set_current(keymap: Arc<Self>) {
        *CURRENT.write().unwrap_or_else(PoisonError::into_inner) = Some(keymap);
    }

    /// What the user has changed.
    pub fn keys(&self) -> &Keys {
        &self.keys
    }

    /// Puts the bindings of the user above the defaults. A line with a problem does not count,
    /// except for conflicts.
    pub fn with_user(keys: &Keys) -> (Self, Vec<Problem>) {
        let mut problems = Vec::new();
        let map = Self {
            keys: keys.clone(),
            user: layer(keys, &registered, &mut problems),
            defaults: Self::standard().defaults.clone(),
        };
        (map, problems)
    }

    /// Lines whose command does not exist yet are left out without a word.
    fn default_with(find: &dyn Fn(&str) -> Option<Bound>) -> Self {
        let keys = Keys::parse("default_keys.toml", DEFAULT).0;
        Self {
            keys: Keys::default(),
            user: Vec::new(),
            defaults: layer(&keys, find, &mut Vec::new()),
        }
    }

    /// What `chords` mean, the most specific context first. The first command that applies should
    /// run. `chords` are the readings of one press, the best one first.
    pub fn find(&self, contexts: Contexts, chords: &[Chord]) -> Vec<&Bound> {
        let active = contexts.iter();
        active
            .filter_map(|context| self.find_in(context, chords))
            .flat_map(|entry| &entry.commands)
            .collect()
    }

    fn find_in(&self, context: Contexts, chords: &[Chord]) -> Option<&Entry> {
        [&self.user, &self.defaults].into_iter().find_map(|layer| {
            chords.iter().find_map(|chord| {
                let mut entries = layer.iter();
                entries.find(|entry| entry.context == context && entry.chord == *chord)
            })
        })
    }

    /// The keys of a command for tooltips, menus and the palette, the main one first.
    pub fn keys_of<'a>(&'a self, command: &'a Command) -> impl Iterator<Item = Chord> + 'a {
        let hidden = |entry: &Entry| {
            let mut user = self.user.iter();
            user.any(|mine| mine.context == entry.context && mine.chord == entry.chord)
        };
        let defaults = self.defaults.iter().filter(move |entry| !hidden(entry));
        let all = self.user.iter().chain(defaults);
        let mut entries: Vec<&Entry> = all
            .filter(|entry| entry.commands.iter().any(|bound| bound.command == *command))
            .collect();
        // Esc ends a slideshow, but S starts it.
        entries.sort_by_key(|entry| entry.context == Contexts::SLIDESHOW);
        entries.into_iter().map(|entry| entry.chord)
    }
}

impl Keymap {
    /// Every key that does something, those of the user first.
    pub fn lines(&self) -> impl Iterator<Item = Line<'_>> {
        let hidden = |entry: &Entry| {
            let mut user = self.user.iter();
            user.any(|mine| mine.context == entry.context && mine.chord == entry.chord)
        };
        let user = self.user.iter().map(|entry| (entry, true));
        let defaults = self.defaults.iter().filter(move |entry| !hidden(entry));
        let all = user.chain(defaults.map(|entry| (entry, false)));
        all.filter(|(entry, _)| !entry.commands.is_empty())
            .map(|(entry, is_own)| Line {
                context: entry.context,
                chord: entry.chord,
                commands: &entry.commands,
                is_own,
            })
    }

    /// The key that runs the command there, with those of the keyboard before the wheel.
    pub fn key_in(&self, command: &Command, contexts: Contexts) -> Option<Chord> {
        let mut keys = self.keys_of(command).filter(|key| {
            let found = self.find(contexts, &[*key]);
            found.iter().any(|bound| bound.command == *command)
        });
        let first = keys.next()?;
        let is_wheel = |key: &Chord| key.trigger.is_wheel();
        if !is_wheel(&first) {
            return Some(first);
        }
        Some(keys.find(|key| !is_wheel(key)).unwrap_or(first))
    }
}

/// Knows the commands of the registry.
fn registered(text: &str) -> Option<Bound> {
    let command = commands::parse(text)?;
    let repeat = commands::find(command.id.0)?.repeat;
    Some(Bound { command, repeat })
}

fn layer(
    keys: &Keys,
    find: &dyn Fn(&str) -> Option<Bound>,
    problems: &mut Vec<Problem>,
) -> Vec<Entry> {
    let mut entries: Vec<Entry> = Vec::with_capacity(keys.bindings.len());
    let mut sources: Vec<(usize, &[String])> = Vec::with_capacity(keys.bindings.len());
    for binding in &keys.bindings {
        let mut report = |kind| {
            let line = binding.line;
            problems.push(Problem { line, kind });
        };
        let Some((name, context)) = CONTEXTS.iter().find(|(name, _)| *name == binding.context)
        else {
            report(ProblemKind::UnknownContext(binding.context.clone()));
            continue;
        };
        let Ok(chord) = binding.key.parse::<Chord>() else {
            report(ProblemKind::UnknownKey(binding.key.clone()));
            continue;
        };
        let mut commands = Vec::with_capacity(binding.commands.len());
        for text in &binding.commands {
            match find(text) {
                Some(bound) => commands.push(bound),
                None => report(ProblemKind::UnknownCommand(text.clone())),
            }
        }
        if commands.is_empty() && !binding.commands.is_empty() {
            continue;
        }
        let mut same = None;
        for (index, entry) in entries.iter().enumerate() {
            if entry.context != *context || !entry.chord.overlaps(chord) {
                continue;
            }
            let is_same = entry.chord == chord;
            if is_same {
                same = Some(index);
            }
            let (other, texts) = sources[index];
            if binding.commands != texts {
                let typed = matches!(entry.chord.trigger, super::Trigger::Typed(_));
                report(ProblemKind::Conflict {
                    context: name,
                    key: chord,
                    other,
                    counts: if typed && !is_same {
                        other
                    } else {
                        binding.line
                    },
                });
            }
        }
        if let Some(index) = same {
            entries.remove(index);
            sources.remove(index);
        }
        entries.push(Entry {
            context: *context,
            chord,
            commands,
        });
        sources.push((binding.line, &binding.commands));
    }
    entries
}

/// One line for the user.
impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "keys.toml, line {}: ", self.line)?;
        match &self.kind {
            ProblemKind::UnknownContext(name) => write!(f, "there is no context {name}"),
            ProblemKind::UnknownKey(name) => write!(f, "there is no key {name}"),
            ProblemKind::UnknownCommand(name) => write!(f, "there is no command {name}"),
            ProblemKind::Conflict {
                context,
                key,
                other,
                counts,
            } => write!(
                f,
                "{key} in {context} already has another command in line {other}, line {counts} counts"
            ),
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// Takes every name for a command. Those in `nav` and `view` repeat.
    fn any(text: &str) -> Option<Bound> {
        let (name, arg) = match text.split_once(' ') {
            Some((name, arg)) => (name, Some(arg.into())),
            None => (text, None),
        };
        let repeats = name.starts_with("nav.") || name.starts_with("view.");
        Some(Bound {
            command: Command {
                id: commands::CommandId(name.to_owned().leak()),
                arg,
            },
            repeat: if repeats {
                Repeat::Allowed
            } else {
                Repeat::Ignored
            },
        })
    }

    /// The default keys as if every command existed.
    pub fn full() -> Arc<Keymap> {
        Arc::new(Keymap::default_with(&any))
    }

    fn names(found: &[&Bound]) -> Vec<String> {
        found
            .iter()
            .map(|bound| bound.command.to_string())
            .collect()
    }

    fn find(map: &Keymap, contexts: Contexts, key: &str) -> Vec<String> {
        names(&map.find(contexts, &[key.parse().unwrap()]))
    }

    fn with(text: &str) -> (Keymap, Vec<String>) {
        let (keys, messages) = Keys::parse("keys.toml", text);
        assert_eq!(messages, [""; 0]);
        let mut problems = Vec::new();
        let map = Keymap {
            keys: keys.clone(),
            user: layer(&keys, &any, &mut problems),
            defaults: full().defaults.clone(),
        };
        (map, problems.iter().map(ToString::to_string).collect())
    }

    /// The tables of the UI spec, sections 8 and 9. A change here is a change for every user.
    #[test]
    fn the_default_keymap_equals_its_snapshot() {
        let mut lines = String::new();
        for (name, context) in CONTEXTS {
            for entry in &full().defaults {
                if entry.context == context {
                    let found: Vec<_> = entry.commands.iter().collect();
                    let commands = names(&found).join(", ");
                    lines += &format!("{name:<11}{:<19}{commands}\n", entry.chord.to_string());
                }
            }
        }
        let expected = include_str!("default_keymap.txt");
        for (line, (new, old)) in lines.lines().zip(expected.lines()).enumerate() {
            assert_eq!(new, old, "line {}", line + 1);
        }
        assert_eq!(lines, expected, "the new keymap is:\n{lines}");
    }

    #[test]
    fn the_defaults_have_no_problem() {
        let (keys, messages) = Keys::parse("default_keys.toml", DEFAULT);
        assert_eq!(messages, [""; 0]);
        let mut problems = Vec::new();
        let entries = layer(&keys, &any, &mut problems);
        assert_eq!(problems, []);
        assert_eq!(entries.len(), keys.bindings.len());
        let mut commands = keys.bindings.iter().flat_map(|binding| &binding.commands);
        let areas = commands::AREA_NAMES;
        let stray = commands.find(|name| {
            let area = name.split('.').next().unwrap_or_default();
            !areas.contains(&area)
        });
        assert_eq!(stray, None);
    }

    #[test]
    fn the_specific_context_comes_first() {
        let map = full();
        let viewer = Contexts::VIEWER | Contexts::EVERYWHERE;
        assert_eq!(
            find(&map, viewer | Contexts::IMAGE, "Right"),
            ["view.pan right", "nav.next"]
        );
        assert_eq!(
            find(&map, viewer | Contexts::PLAYBACK, "Right"),
            ["playback.seek short"]
        );
        let sphere = viewer | Contexts::PANORAMA | Contexts::PLAYBACK;
        assert_eq!(
            find(&map, sphere, "Right"),
            ["model.turn right", "playback.seek short"]
        );
        assert_eq!(find(&map, viewer, "Right"), [""; 0]);
        assert_eq!(
            find(&map, Contexts::BROWSER | Contexts::EVERYWHERE, "Ctrl+Q"),
            ["app.quit"]
        );
    }

    #[test]
    fn the_user_wins_and_can_take_a_key_away() {
        let (map, problems) = with(
            "[image]\n\"KeyL\" = \"view.zoom_lock\"\n\"x\" = \"none\"\n\
             [viewer]\n\"PageDown\" = \"nav.last\"\n",
        );
        assert_eq!(problems, [""; 0]);
        let image = Contexts::IMAGE | Contexts::VIEWER;
        let key_l = ["L".parse().unwrap(), "KeyL".parse().unwrap()];
        // The place of the user comes before the letter of the defaults.
        assert_eq!(names(&map.find(image, &key_l)), ["view.zoom_lock"]);
        assert_eq!(find(&map, image, "X"), [""; 0]);
        let keys = |command: &str| {
            let command = any(command).unwrap().command;
            let keys: Vec<_> = map.keys_of(&command).map(|key| key.to_string()).collect();
            keys
        };
        assert_eq!(keys("nav.last"), ["PageDown", "End", "Ctrl+End"]);
        assert!(!keys("nav.next").contains(&"PageDown".to_owned()));
    }

    #[test]
    fn conflicts_and_mistakes_are_reported_with_their_lines() {
        let (map, problems) = with(
            "[image]\n\
             \"Ctrl+Shift+J\" = \"image.one\"\n\
             \"Shift+Ctrl+J\" = \"image.two\"\n\
             \"W\" = \"image.one\"\n\
             \"KeyW\" = \"image.two\"\n\
             \"KeyE\" = \"image.one\"\n\
             \"E\" = \"image.one\"\n\
             \"Ctrl+Nope\" = \"image.one\"\n\
             [viewer]\n\
             \"W\" = \"image.three\"\n\
             [picture]\n\
             \"W\" = \"image.three\"\n",
        );
        assert_eq!(
            problems,
            [
                "keys.toml, line 3: Ctrl+Shift+J in image already has another command in line 2, \
                 line 3 counts",
                "keys.toml, line 5: KeyW in image already has another command in line 4, \
                 line 4 counts",
                "keys.toml, line 8: there is no key Ctrl+Nope",
                "keys.toml, line 12: there is no context picture",
            ]
        );
        assert_eq!(find(&map, Contexts::IMAGE, "Ctrl+Shift+J"), ["image.two"]);
    }

    #[test]
    fn a_command_that_does_not_exist_leaves_the_default() {
        let text = "[everywhere]\n\"Ctrl+Q\" = \"app.explode\"\n";
        let keys = Keys::parse("keys.toml", text).0;
        let (map, problems) = Keymap::with_user(&keys);
        assert_eq!(
            problems,
            [Problem {
                line: 2,
                kind: ProblemKind::UnknownCommand("app.explode".into()),
            }]
        );
        assert_eq!(find(&map, Contexts::EVERYWHERE, "Ctrl+Q"), ["app.quit"]);
    }
}
