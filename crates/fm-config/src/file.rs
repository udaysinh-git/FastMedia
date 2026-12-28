//! Reads and writes the TOML files so that the user can edit them too: comments, order and unknown
//! keys stay, and a crash never leaves half a file.

use std::fs::{self, File};
use std::io::{self, Write};
use std::ops::Range;
use std::path::Path;

use toml_edit::{Document, DocumentMut, Item, Table, Value};

/// `None` when there is no file. The error is a line for the user.
pub(crate) fn read(path: &Path) -> Result<Option<String>, String> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("{}: {error}", name(path))),
    }
}

/// The error names the line. `file` is the name in it.
pub(crate) fn parse<'t>(file: &str, text: &'t str) -> Result<Document<&'t str>, String> {
    Document::parse(text).map_err(|error| {
        let line = line(text, error.span());
        format!("{file}, line {line}: {}", error.message())
    })
}

pub(crate) fn name(path: &Path) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str());
    name.to_string_lossy().into_owned()
}

pub(crate) fn line(text: &str, span: Option<Range<usize>>) -> usize {
    let start = span.map_or(0, |span| span.start).min(text.len());
    text.as_bytes()[..start]
        .iter()
        .filter(|byte| **byte == b'\n')
        .count()
        + 1
}

/// Changes a file in place. A file that is not TOML is an error, so that a slip of the user in the
/// editor does not cost the other settings.
pub(crate) fn edit(path: &Path, change: impl FnOnce(&mut Table)) -> io::Result<()> {
    let broken = |message| io::Error::new(io::ErrorKind::InvalidData, message);
    let text = read(path).map_err(broken)?;
    let mut document = match &text {
        Some(text) => parse(&name(path), text).map_err(broken)?.into_mut(),
        None => fresh(),
    };
    change(document.as_table_mut());
    let new = document.to_string();
    if text.as_ref() == Some(&new) {
        return Ok(());
    }
    write(path, &new)
}

pub(crate) fn fresh() -> DocumentMut {
    let mut document = DocumentMut::new();
    document.insert("version", toml_edit::value(1));
    document
}

/// Writes beside the file first, then takes its place.
pub(crate) fn write(path: &Path, text: &str) -> io::Result<()> {
    // The file can be a link to another folder, and the link has to stay.
    let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let mut beside = path.clone().into_os_string();
    beside.push(format!(".{}.tmp", std::process::id()));
    let written = File::create(&beside)
        .and_then(|mut file| {
            file.write_all(text.as_bytes())?;
            file.sync_all()
        })
        .and_then(|()| fs::rename(&beside, &path));
    if written.is_err() {
        // The first error says more.
        let _ = fs::remove_file(&beside);
    }
    written
}

/// Sets one value and keeps the comments around it.
pub(crate) fn set(root: &mut Table, section: &str, key: &str, mut value: Value) {
    let item = root.entry(section).or_insert_with(toml_edit::table);
    if !item.is_table_like() {
        *item = toml_edit::table();
    }
    let Some(table) = item.as_table_like_mut() else {
        return;
    };
    match table.get_mut(key) {
        Some(item) => {
            if let Some(old) = item.as_value() {
                *value.decor_mut() = old.decor().clone();
            }
            *item = Item::Value(value);
        }
        None => {
            table.insert(key, Item::Value(value));
        }
    }
}

pub(crate) fn remove(root: &mut Table, section: &str, key: &str) {
    let section = root.get_mut(section).and_then(Item::as_table_like_mut);
    if let Some(table) = section {
        table.remove(key);
    }
}

pub(crate) fn get<'t>(root: &'t Table, section: &str, key: &str) -> Option<&'t Item> {
    root.get(section)?.as_table_like()?.get(key)
}

/// A list of texts. `None` when there is none or when something else is in it.
pub(crate) fn texts(root: &Table, section: &str, key: &str) -> Option<Vec<String>> {
    let array = get(root, section, key)?.as_array()?;
    let texts = array.iter().map(|value| value.as_str().map(str::to_owned));
    texts.collect()
}

pub(crate) fn set_texts(root: &mut Table, section: &str, key: &str, texts: &[String]) {
    let array = texts.iter().map(String::as_str).collect();
    set(root, section, key, Value::Array(array));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_edit_keeps_comments_order_and_unknown_keys() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.toml");
        let text =
            "# mine\n[image]\n# the grid\npixel_grid = true # always\nfuture = 3\n\n[other]\n";
        fs::write(&path, text).unwrap();
        edit(&path, |root| set(root, "image", "pixel_grid", false.into())).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            text.replace("= true", "= false")
        );
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
    }

    #[test]
    fn an_edit_makes_the_folder_and_the_file() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("config/a.toml");
        edit(&path, |root| set(root, "viewer", "fit", "all".into())).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "version = 1\n\n[viewer]\nfit = \"all\"\n"
        );
    }

    #[test]
    fn an_edit_does_not_touch_a_broken_file() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.toml");
        fs::write(&path, "a = 1\nb = = 2\n").unwrap();
        let error = edit(&path, |root| set(root, "viewer", "fit", "all".into())).unwrap_err();
        assert!(error.to_string().starts_with("a.toml, line 2: "), "{error}");
        assert_eq!(fs::read_to_string(&path).unwrap(), "a = 1\nb = = 2\n");
    }
}
