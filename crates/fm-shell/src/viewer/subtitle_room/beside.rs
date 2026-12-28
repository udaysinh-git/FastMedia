//! Subtitles and sound in files beside a film. mpv finds and chooses those with the name of the
//! film itself. The others are only offered in the menus.

use std::fs;
use std::path::{Path, PathBuf};

use fm_config::SubtitleSearch;

use crate::places::is_subtitle;

/// In small letters.
const FOLDERS: [&str; 3] = ["subs", "subtitles", "sub"];
const SOUNDS: [&str; 11] = [
    "mka", "m4a", "ac3", "eac3", "dts", "aac", "mp3", "flac", "ogg", "opus", "wav",
];
/// The player opens each of them.
const MOST: usize = 20;

#[derive(Debug, Default)]
pub(super) struct Beside {
    /// With the name of the film. mpv finds them itself on local disks.
    pub own: Vec<PathBuf>,
    pub subtitles: Vec<PathBuf>,
    pub sounds: Vec<PathBuf>,
}

/// Reads the folder of the film and those for subtitles in it, so not on the interface thread.
pub(super) fn find(film: &Path, search: SubtitleSearch) -> Beside {
    look(film, search, &list)
}

/// The same on a server, whose folders `list` reads. The paths have the slashes of the server.
pub(super) fn find_remote(
    film: &Path,
    search: SubtitleSearch,
    list: &dyn Fn(&Path) -> Vec<PathBuf>,
) -> Beside {
    let mut found = look(film, search, list);
    let all = found.own.iter().chain(&found.subtitles);
    let lists: Vec<PathBuf> = all.filter(|file| is(file, "idx")).cloned().collect();
    // The player would look for the pictures of such a list on the local disk.
    let is_usable = |file: &PathBuf| {
        let mut lists = lists.iter();
        !lists.any(|list| list.with_extension("") == file.with_extension(""))
    };
    found.own.retain(is_usable);
    found.subtitles.retain(is_usable);
    found
}

fn look(film: &Path, search: SubtitleSearch, list: &dyn Fn(&Path) -> Vec<PathBuf>) -> Beside {
    let mut found = Beside::default();
    let Some(folder) = film.parent() else {
        return found;
    };
    let name = stem(film);
    let mut folders = Vec::new();
    for file in list(folder) {
        let own = stem(&file);
        if is_subtitle(&file) {
            if has_same_name(&name, &own) {
                found.own.push(file);
            } else if search == SubtitleSearch::Fuzzy && is_like(&name, &own) {
                found.subtitles.push(file);
            }
        } else if is_sound(&file) {
            if file != film && has_same_name(&name, &own) {
                found.sounds.push(file);
            }
        } else if FOLDERS.contains(&own.as_str()) {
            folders.push(file);
        }
    }
    for folder in folders {
        for file in list(&folder) {
            let own = stem(&file);
            if is_subtitle(&file) {
                if has_same_name(&name, &own) {
                    found.own.push(file);
                } else if may_belong(&name, &own) {
                    found.subtitles.push(file);
                }
            } else if file
                .file_name()
                .is_some_and(|own| own.to_string_lossy().to_lowercase() == name)
            {
                // A folder for each film.
                let files = list(&file).into_iter();
                found
                    .subtitles
                    .extend(files.filter(|file| is_subtitle(file)));
            }
        }
    }
    drop_pictures(&mut found.subtitles);
    found.subtitles.truncate(MOST);
    found.sounds.truncate(MOST);
    found
}

fn is(file: &Path, name: &str) -> bool {
    let extension = file.extension();
    extension.is_some_and(|extension| extension.eq_ignore_ascii_case(name))
}

/// The pictures of an `.idx` file are in a `.sub` file, which mpv opens itself.
pub(super) fn drop_pictures(files: &mut Vec<PathBuf>) {
    let lists: Vec<PathBuf> = files
        .iter()
        .filter(|file| is(file, "idx"))
        .cloned()
        .collect();
    files.retain(|file| {
        let own = |list: &PathBuf| list.with_extension("") == file.with_extension("");
        !is(file, "sub") || !lists.iter().any(own)
    });
}

/// In the order of their names. Empty for a file and for a folder that cannot be read.
fn list(folder: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
    files.sort();
    files
}

/// The name without its extension, in small letters.
fn stem(file: &Path) -> String {
    let stem = file.file_stem().unwrap_or_default();
    stem.to_string_lossy().trim().to_lowercase()
}

fn is_sound(file: &Path) -> bool {
    let extension = file.extension().unwrap_or_default();
    SOUNDS.iter().any(|one| extension.eq_ignore_ascii_case(one))
}

/// The rule of mpv for `sub-auto=exact`: the name of the film, with a short language or without.
fn has_same_name(film: &str, other: &str) -> bool {
    let Some(rest) = other.strip_prefix(film) else {
        return false;
    };
    let language = rest.strip_prefix(['.', '(', '[']).unwrap_or_default();
    let language = language.trim_end_matches([')', ']']);
    let is_language = (2..=3).contains(&language.len())
        && language.bytes().all(|byte| byte.is_ascii_alphabetic());
    rest.is_empty() || is_language
}

fn words(name: &str) -> Vec<&str> {
    let words = name.split(|letter: char| !letter.is_alphanumeric());
    words.filter(|word| !word.is_empty()).collect()
}

/// `s01e02`
fn episode<'a>(words: &[&'a str]) -> Option<&'a str> {
    let is_number = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    let mut words = words.iter().copied();
    words.find(|word| {
        let parts = word.strip_prefix('s').and_then(|word| word.split_once('e'));
        parts.is_some_and(|(season, episode)| is_number(season) && is_number(episode))
    })
}

/// False for the subtitles of another episode.
fn may_belong(film: &str, other: &str) -> bool {
    let (film, other) = (words(film), words(other));
    let both = episode(&film).zip(episode(&other));
    both.is_none_or(|(film, other)| film == other)
}

/// Both begin with the same word and share half of the shorter name.
fn is_like(film: &str, other: &str) -> bool {
    if !may_belong(film, other) {
        return false;
    }
    let (film_words, other_words) = (words(film), words(other));
    let shared = other_words.iter().filter(|word| film_words.contains(word));
    let shorter = film_words.len().min(other_words.len());
    let begins = !other_words.is_empty() && film_words.first() == other_words.first();
    other.contains(film) || begins && 2 * shared.count() >= shorter
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_that_belong_to_a_film_are_found() {
        let folder = tempfile::tempdir().unwrap();
        let film = folder.path().join("Show.S01E02.1080p.mkv");
        let own = "Subs/Show.S01E02.1080p";
        fs::create_dir_all(folder.path().join(own)).unwrap();
        for name in [
            "Show.S01E02.1080p.mkv",
            // mpv takes these two itself.
            "Show.S01E02.1080p.srt",
            "Show.S01E02.1080p.en.srt",
            "Show.S01E02.1080p.de.mka",
            "Show S01E02 English.srt",
            "Show S01E03 English.srt",
            "Other.srt",
            "Subs/2_English.srt",
            "Subs/Show.S01E03.srt",
            "Subs/Show.S01E02.1080p/3_French.srt",
            "Subs/dvd.idx",
            "Subs/dvd.sub",
        ] {
            fs::write(folder.path().join(name), b"").unwrap();
        }
        let names = |files: Vec<PathBuf>| {
            let names = files.iter().map(|file| file.file_name().unwrap());
            let mut names: Vec<_> = names
                .map(|name| name.to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        };
        let found = find(&film, SubtitleSearch::Exact);
        let in_folder = ["2_English.srt", "3_French.srt", "dvd.idx"];
        assert_eq!(names(found.subtitles), in_folder);
        assert_eq!(names(found.sounds), ["Show.S01E02.1080p.de.mka"]);
        let own = ["Show.S01E02.1080p.en.srt", "Show.S01E02.1080p.srt"];
        assert_eq!(names(found.own), own);
        // On a server nobody else looks for them, and pictures of subtitles cannot be used.
        let found = find_remote(&film, SubtitleSearch::Exact, &list);
        assert_eq!(names(found.own), own);
        assert_eq!(names(found.subtitles), in_folder[..2]);
        let found = find(&film, SubtitleSearch::Fuzzy);
        let mut all = in_folder.to_vec();
        all.insert(2, "Show S01E02 English.srt");
        assert_eq!(names(found.subtitles), all);
    }
}
