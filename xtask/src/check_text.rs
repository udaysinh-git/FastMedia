//! Fails on missing ids, unknown ids and differing arguments in `locales/`.

use std::fs;
use std::path::Path;

use crate::gen_text::{ENGLISH, LOCALES, Language, OUTPUT, root, table};

pub fn run() -> Result<(), String> {
    let root = root()?;
    let folder = root.join(LOCALES);
    let english = Language::read(&folder.join(ENGLISH))?;
    let mut problems = Vec::new();

    let written = fs::read_to_string(root.join(OUTPUT)).unwrap_or_default();
    if written.replace("\r\n", "\n") != table(&english) {
        problems.push(format!("{OUTPUT} is old, run cargo xtask gen-text"));
    }

    let mut languages = 1;
    let entries =
        fs::read_dir(&folder).map_err(|error| format!("cannot read {LOCALES}: {error}"))?;
    for entry in entries {
        let entry = entry.map_err(|error| format!("cannot read {LOCALES}: {error}"))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name != ENGLISH && entry.path().is_dir() {
            languages += 1;
            problems.extend(differences(
                &name,
                &english,
                &Language::read(&entry.path())?,
            ));
        }
    }

    for folder in ["crates", "apps"] {
        search(&root.join(folder), &mut |file, text| {
            for id in used_ids(text) {
                if !english.messages.contains_key(id) {
                    problems.push(format!("{}: no text has the id {id}", file.display()));
                }
            }
        })?;
    }

    if problems.is_empty() {
        println!(
            "check-text: {} texts in {languages} languages",
            english.messages.len()
        );
        Ok(())
    } else {
        Err(problems.join("\n"))
    }
}

fn differences(name: &str, english: &Language, other: &Language) -> Vec<String> {
    let mut problems = Vec::new();
    for (id, arguments) in &english.messages {
        match other.messages.get(id) {
            None => problems.push(format!("{name}: {id} is missing")),
            Some(theirs) if theirs != arguments => problems.push(format!(
                "{name}: {id} has the arguments {theirs:?}, but English has {arguments:?}"
            )),
            Some(_) => {}
        }
    }
    for id in other.messages.keys() {
        if !english.messages.contains_key(id) {
            problems.push(format!("{name}: {id} does not exist in English"));
        }
    }
    problems
}

/// Ids in `TextId("...")`. The compiler checks those of `t!` itself.
fn used_ids(code: &str) -> impl Iterator<Item = &str> {
    code.lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .flat_map(|line| line.split("TextId(\"").skip(1))
        .filter_map(|rest| rest.split_once('"'))
        .map(|(id, _)| id)
}

fn search(folder: &Path, found: &mut impl FnMut(&Path, &str)) -> Result<(), String> {
    let say = |error| format!("cannot read {}: {error}", folder.display());
    for entry in fs::read_dir(folder).map_err(say)? {
        let path = entry.map_err(say)?.path();
        if path.is_dir() {
            search(&path, found)?;
        } else if path.extension().is_some_and(|name| name == "rs") {
            found(&path, &fs::read_to_string(&path).map_err(say)?);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gen_text::messages;

    fn language(text: &str) -> Language {
        Language {
            areas: Vec::new(),
            messages: messages(text).into_iter().collect(),
        }
    }

    #[test]
    fn every_kind_of_difference_is_reported() {
        let english = language("a = A\nb = B { $count }\nc = C\n");
        let same = language("a = Ah\nb = { $count } Beh\nc = Ceh\n");
        assert!(differences("de", &english, &same).is_empty());
        let other = language("a = Ah\nb = Beh { $number }\nd = Deh\n");
        let problems = differences("de", &english, &other);
        assert_eq!(problems.len(), 3, "{problems:?}");
    }

    #[test]
    fn ids_in_comments_do_not_count() {
        let code = "/// Such as TextId(\"no\").\nlet a = [TextId(\"one\"), TextId(\"two\")];\n";
        assert_eq!(used_ids(code).collect::<Vec<_>>(), ["one", "two"]);
    }
}
