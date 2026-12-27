//! Writes the table of text ids that the macro `t!` of `fm-ui` checks against.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::fs;
use std::path::{Path, PathBuf};

pub const OUTPUT: &str = "crates/fm-ui/src/text/ids.rs";
pub const LOCALES: &str = "locales";
pub const ENGLISH: &str = "en";

/// The texts of one language: areas, and the arguments of each id.
#[derive(Debug, Default)]
pub struct Language {
    pub areas: Vec<String>,
    pub messages: BTreeMap<String, BTreeSet<String>>,
}

pub fn root() -> Result<PathBuf, String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent();
    Ok(root.ok_or("xtask has no parent folder")?.to_owned())
}

pub fn run() -> Result<(), String> {
    let root = root()?;
    let code = table(&Language::read(&root.join(LOCALES).join(ENGLISH))?);
    fs::write(root.join(OUTPUT), code)
        .map_err(|error| format!("cannot write {OUTPUT}: {error}"))?;
    println!("gen-text: wrote {OUTPUT}");
    Ok(())
}

impl Language {
    pub fn read(folder: &Path) -> Result<Self, String> {
        let say = |error| format!("cannot read {}: {error}", folder.display());
        let mut files: Vec<PathBuf> = fs::read_dir(folder)
            .and_then(|entries| entries.map(|entry| Ok(entry?.path())).collect())
            .map_err(say)?;
        files.retain(|file| file.extension().is_some_and(|name| name == "ftl"));
        files.sort();
        let mut language = Self::default();
        for file in files {
            let text = fs::read_to_string(&file).map_err(say)?;
            let area = file.file_stem().unwrap_or_default().to_string_lossy();
            for (id, arguments) in messages(&text) {
                if language.messages.insert(id.clone(), arguments).is_some() {
                    return Err(format!("{}: {id} exists twice", file.display()));
                }
            }
            language.areas.push(area.into_owned());
        }
        Ok(language)
    }
}

/// Ids with the names of their arguments. Reads what our files use of Fluent: messages, terms,
/// selectors and lines that go on with a space in front.
pub fn messages(text: &str) -> Vec<(String, BTreeSet<String>)> {
    let mut messages: Vec<(String, BTreeSet<String>)> = Vec::new();
    for line in text.lines() {
        if line.starts_with('#') {
            continue;
        }
        if !line.starts_with([' ', '}', '\t'])
            && let Some((id, _)) = line.split_once('=')
        {
            messages.push((id.trim().to_owned(), BTreeSet::new()));
        }
        if let Some((_, arguments)) = messages.last_mut() {
            for part in line.split('$').skip(1) {
                let end = part.find(|c: char| !c.is_ascii_alphanumeric() && !"-_".contains(c));
                arguments.insert(part[..end.unwrap_or(part.len())].to_owned());
            }
        }
    }
    messages
}

pub fn table(english: &Language) -> String {
    let mut code = String::from(
        "//! The English texts. Written by `cargo xtask gen-text`, run it after a change in\n\
         //! `locales/en/`.\n\n\
         /// The files of `locales/en/`.\n\
         pub(super) const ENGLISH: &[&str] = &[\n",
    );
    for area in &english.areas {
        let _ = writeln!(
            code,
            "    include_str!(\"../../../../locales/en/{area}.ftl\"),"
        );
    }
    code.push_str(
        "];\n\n/// Every id with its arguments.\n#[rustfmt::skip]\npub(super) const IDS: &[(&str, &[&str])] = &[\n",
    );
    for (id, arguments) in &english.messages {
        // Terms are for use in other messages only.
        if !id.starts_with('-') {
            let arguments: Vec<_> = arguments.iter().map(|name| format!("{name:?}")).collect();
            let _ = writeln!(code, "    ({id:?}, &[{}]),", arguments.join(", "));
        }
    }
    code.push_str("];\n");
    code
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_and_arguments_are_found() {
        let text = "# a = comment with $dollar\n\
            open = Open\n\
            left = { $count ->\n    [one] { $count } file\n   *[other] { $count } files in { $place-name }\n}\n\
            -brand = FastMedia\n";
        let found = messages(text);
        let names: Vec<_> = found.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(names, ["open", "left", "-brand"]);
        assert!(found[0].1.is_empty());
        assert_eq!(
            found[1].1.iter().collect::<Vec<_>>(),
            ["count", "place-name"]
        );
    }
}
