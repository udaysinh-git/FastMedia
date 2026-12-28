//! Everything that the palette can find without looking at the window: commands and settings.

use std::sync::OnceLock;

use fm_config::schema::{self, Kind, Setting, Store};
use fm_ui::text;

use super::find::Folded;
use crate::commands::{self, Command, CommandDef, choices, title_id};

#[derive(Clone, Debug)]
pub(super) enum Target {
    Command(Command),
    /// A command that asks for one of its choices first.
    Parent(&'static str),
    Setting(&'static Setting),
}

pub(super) struct Entry {
    pub target: Target,
    pub title: String,
    pub folded: Folded,
    /// Words that find it although the title does not have them.
    pub others: Folded,
    /// `None` for a setting.
    pub def: Option<&'static CommandDef>,
}

/// Made once. The first call takes a few milliseconds, so a worker makes it at the start.
pub(crate) fn warm_up() {
    index();
}

pub(super) fn index() -> &'static [Entry] {
    static INDEX: OnceLock<Vec<Entry>> = OnceLock::new();
    INDEX.get_or_init(|| {
        let listed = commands::all().filter(|def| def.palette && def.name != "app.palette");
        let settings = schema::all().filter(|setting| {
            // The page does not let the user change the others.
            setting.wired || setting.store == Store::Settings
        });
        listed
            .flat_map(of_command)
            .chain(settings.map(of_setting))
            .collect()
    })
}

fn of_command(def: &'static CommandDef) -> Vec<Entry> {
    let id = title_id(def.name);
    let words = text::lookup(&format!("{id}-words"), &[]).unwrap_or_default();
    let entry = |target, title: String, others: &str| Entry {
        folded: Folded::new(&title),
        others: Folded::new(others),
        title,
        target,
        def: Some(def),
    };
    let own = text::format(&id, &[]);
    let choices = choices::of(def.name).filter(|choices| choices.is_needed);
    let Some(choices) = choices else {
        let command = Command::new(def.name);
        return vec![entry(Target::Command(command), own, &words)];
    };
    if !choices.is_listed {
        return Vec::new();
    }
    let others = format!("{own} {words}");
    let parent = entry(Target::Parent(def.name), own, &words);
    let each = choices.args.iter().map(|arg| {
        let command = choices::with(def.name, arg);
        let title = choices::title(&command);
        entry(Target::Command(command), title, &others)
    });
    std::iter::once(parent).chain(each).collect()
}

fn of_setting(setting: &'static Setting) -> Entry {
    let id = setting.text_id();
    let title = text::format(&id, &[]);
    let mut others = format!("{} {}", setting.key, setting.key.replace(['.', '_'], " "));
    for more in ["words", "about"] {
        if let Some(more) = text::lookup(&format!("{id}-{more}"), &[]) {
            others.push(' ');
            others.push_str(&more);
        }
    }
    for name in names(setting) {
        if let Some(choice) = text::lookup(&setting.choice_id(name), &[]) {
            others.push(' ');
            others.push_str(&choice);
        }
    }
    Entry {
        target: Target::Setting(setting),
        folded: Folded::new(&title),
        others: Folded::new(&others),
        title,
        def: None,
    }
}

/// The choices that can be made in a list.
pub(super) fn names(setting: &Setting) -> &'static [&'static str] {
    match setting.kind {
        Kind::Choice(names, _) => names,
        _ => &[],
    }
}
