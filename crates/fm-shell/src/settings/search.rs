//! Finds settings by words: each typed word has to start a word of the title, of the line below
//! it, of a choice, of the key or of the hidden words.

use fm_config::schema::{self, Kind, Setting};
use fm_ui::text;

/// The words of all settings, in the order of the page.
pub(super) struct Index(Vec<Entry>);

struct Entry {
    section: usize,
    setting: &'static Setting,
    /// Without those of the choices.
    words: Vec<String>,
    choices: Vec<(String, Vec<String>)>,
}

/// A setting that was found.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Hit {
    pub section: usize,
    pub setting: &'static Setting,
    /// The choice that has the word, when nothing else does.
    pub choice: Option<String>,
}

impl Index {
    pub fn new() -> Self {
        let sections = schema::SECTIONS.iter().enumerate();
        let entries = sections.flat_map(|(section, all)| {
            all.settings
                .iter()
                .map(move |setting| Entry::new(section, setting))
        });
        Self(entries.collect())
    }

    /// A whole key finds only its setting.
    pub fn find(&self, typed: &str) -> Vec<Hit> {
        let exact = schema::find(typed.trim()).map(|setting| setting.key);
        let typed = words(typed);
        let entries = self
            .0
            .iter()
            .filter(|entry| !typed.is_empty() && exact.is_none_or(|key| entry.setting.key == key));
        entries.filter_map(|entry| entry.matches(&typed)).collect()
    }
}

impl Entry {
    fn new(section: usize, setting: &'static Setting) -> Self {
        let id = setting.text_id();
        let mut own = words(setting.key);
        own.extend(words(&text::format(&id, &[])));
        for more in ["about", "words"] {
            let more = text::lookup(&format!("{id}-{more}"), &[]);
            own.extend(words(&more.unwrap_or_default()));
        }
        let names = match setting.kind {
            Kind::Choice(names, _) | Kind::Ticks(names) | Kind::Place { names, .. } => names,
            _ => &[],
        };
        let choices = names.iter().map(|name| {
            let choice = text::format(&setting.choice_id(name), &[]);
            let words = words(&choice);
            (choice, words)
        });
        Self {
            section,
            setting,
            words: own,
            choices: choices.collect(),
        }
    }

    fn matches(&self, typed: &[String]) -> Option<Hit> {
        let mut choice = None;
        for word in typed {
            let starts = |known: &String| known.starts_with(word.as_str());
            if self.words.iter().any(starts) {
                continue;
            }
            let mut choices = self.choices.iter();
            let (name, _) = choices.find(|(_, words)| words.iter().any(starts))?;
            choice.get_or_insert_with(|| name.clone());
        }
        Some(Hit {
            section: self.section,
            setting: self.setting,
            choice,
        })
    }
}

fn words(text: &str) -> Vec<String> {
    let lower = text.to_lowercase();
    let parts = lower.split(|sign: char| !sign.is_alphanumeric());
    parts
        .filter(|part| !part.is_empty())
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(typed: &str) -> Vec<&'static str> {
        let hits = Index::new().find(typed);
        hits.iter().map(|hit| hit.setting.key).collect()
    }

    #[test]
    fn words_are_found_by_their_beginning_everywhere() {
        assert!(keys("Fold").contains(&"browser.folder_thumbnails"));
        assert!(!keys("umbnail").contains(&"browser.folder_thumbnails"));
        assert_eq!(keys("viewer.fit"), ["viewer.fit"]);
        // One of the hidden words.
        assert!(keys("night").contains(&"appearance.theme"));
        assert!(keys("").is_empty() && keys(" .").is_empty());
        assert!(keys("zzz").is_empty());
    }

    #[test]
    fn a_word_of_a_choice_names_the_choice() {
        let hits = Index::new().find("theme dark");
        let theme = hits
            .iter()
            .find(|hit| hit.setting.key == "appearance.theme");
        assert_eq!(theme.and_then(|hit| hit.choice.as_deref()), None);
        let hits = Index::new().find("free window");
        let open = hits
            .iter()
            .find(|hit| hit.setting.key == "general.open_files_in");
        assert_eq!(
            open.and_then(|hit| hit.choice.as_deref()),
            Some("A free window")
        );
    }

    #[test]
    fn every_setting_has_its_texts() {
        let has = |id: &str| assert!(text::lookup(id, &[]).is_some(), "no text {id}");
        for section in &schema::SECTIONS {
            has(&format!("set-section-{}", section.name));
            for setting in section.settings {
                has(&setting.text_id());
                if let Some(group) = setting.group {
                    has(&format!("set-group-{group}"));
                }
                if let Kind::Choice(names, _) | Kind::Ticks(names) | Kind::Place { names, .. } =
                    setting.kind
                {
                    for name in names {
                        has(&setting.choice_id(name));
                    }
                }
            }
        }
    }
}
