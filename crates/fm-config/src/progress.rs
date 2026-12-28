//! Where films, long recordings and documents were left, across restarts, and the tracks that were
//! chosen in a folder: `progress.toml`. The keys are digests, so that the file names no path, no
//! server and no account.

use std::io;

use serde::{Deserialize, Serialize};

use crate::{Paths, file};

const FILE: &str = "progress.toml";
const MOST_FILES: usize = 500;
const MOST_FOLDERS: usize = 200;

/// The newest first.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Progress {
    files: Vec<FilePlace>,
    folders: Vec<FolderTracks>,
    units: Vec<FolderUnit>,
}

/// What the numbers in the models of a folder count.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
struct FolderUnit {
    key: String,
    /// The word that `model.unit` has for it.
    unit: String,
}

/// Where one file was left.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct FilePlace {
    /// Of its path or address.
    pub key: String,
    /// Size and date of the file that was left. Another one under the same name starts anew.
    pub size: Option<u64>,
    /// Nanoseconds since 1970.
    pub date: Option<i64>,
    pub seconds: Option<f64>,
    pub speed: Option<f32>,
    /// How the user has turned a film, as a number of EXIF.
    pub turn: Option<u8>,
}

/// What the user has chosen for a film of a folder.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct FolderTracks {
    pub key: String,
    pub audio: Option<TrackChoice>,
    pub subtitles: Option<TrackChoice>,
}

/// A track, described so that it is found in the next film.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct TrackChoice {
    /// From 1. Zero is for no subtitles.
    pub number: i64,
    pub language: Option<String>,
    pub title: Option<String>,
}

impl FilePlace {
    /// Nothing is worth keeping.
    pub fn is_empty(&self) -> bool {
        self.seconds.is_none() && self.speed.is_none() && self.turn.is_none()
    }

    /// Whether it can be the same file. What is not known yet does not count.
    pub fn is_of(&self, size: Option<u64>, date: Option<i64>) -> bool {
        fn agree<T: PartialEq>(one: Option<T>, other: Option<T>) -> bool {
            one.zip(other).is_none_or(|(one, other)| one == other)
        }
        agree(self.size, size) && agree(self.date, date)
    }

    /// Whether it is the same file, whatever its name is now. Both have to be known.
    fn is_twin(&self, size: Option<u64>, date: Option<i64>) -> bool {
        self.size.is_some() && self.date.is_some() && (self.size, self.date) == (size, date)
    }
}

impl Progress {
    /// A missing or damaged file gives an empty list.
    pub(crate) fn load(paths: &Paths) -> Self {
        let text = file::read(&paths.config.join(FILE)).ok().flatten();
        text.and_then(|text| toml::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub(crate) fn save(&self, paths: &Paths) -> io::Result<()> {
        let path = paths.config.join(FILE);
        let text = toml::to_string(self).map_err(io::Error::other)?;
        let old = file::read(&path).ok().flatten();
        if old.as_ref().is_some_and(|old| *old == text) || old.is_none() && *self == Self::default()
        {
            return Ok(());
        }
        file::write(&path, &text)
    }

    pub fn file(&self, key: &str) -> Option<&FilePlace> {
        self.files.iter().find(|file| file.key == key)
    }

    /// A file with this size and date under another path. It has a new name or a new folder.
    pub fn moved(&self, size: u64, date: Option<i64>) -> Option<&FilePlace> {
        let mut files = self.files.iter();
        files.find(|file| file.is_twin(Some(size), date))
    }

    /// Takes the place of what was known of the file, also under its old name. One that is empty is
    /// forgotten.
    pub fn note(&mut self, place: FilePlace) {
        self.files
            .retain(|file| file.key != place.key && !file.is_twin(place.size, place.date));
        if !place.is_empty() {
            self.files.insert(0, place);
            self.files.truncate(MOST_FILES);
        }
    }

    pub fn folder(&self, key: &str) -> Option<&FolderTracks> {
        self.folders.iter().find(|folder| folder.key == key)
    }

    pub fn choose(&mut self, tracks: FolderTracks) {
        self.folders.retain(|folder| folder.key != tracks.key);
        self.folders.insert(0, tracks);
        self.folders.truncate(MOST_FOLDERS);
    }

    pub fn unit(&self, folder: &str) -> Option<&str> {
        let found = self.units.iter().find(|one| one.key == folder);
        found.map(|one| one.unit.as_str())
    }

    pub fn choose_unit(&mut self, folder: &str, unit: &str) {
        self.units.retain(|one| one.key != folder);
        let one = FolderUnit {
            key: folder.to_owned(),
            unit: unit.to_owned(),
        };
        self.units.insert(0, one);
        self.units.truncate(MOST_FOLDERS);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_survive_and_the_oldest_go() {
        let folder = tempfile::tempdir().unwrap();
        let paths = Paths {
            config: folder.path().to_owned(),
            ..Paths::default()
        };
        let place = |number: usize| FilePlace {
            key: number.to_string(),
            size: Some(5),
            seconds: Some(90.25),
            ..FilePlace::default()
        };
        let mut progress = Progress::load(&paths);
        (0..=MOST_FILES).for_each(|number| progress.note(place(number)));
        progress.choose(FolderTracks {
            key: "a".into(),
            audio: Some(TrackChoice {
                number: 2,
                language: Some("ja".into()),
                title: None,
            }),
            subtitles: Some(TrackChoice::default()),
        });
        progress.choose_unit("a", "mm");
        progress.choose_unit("a", "inch");
        assert_eq!(progress.unit("a"), Some("inch"));
        progress.save(&paths).unwrap();
        let mut read = Progress::load(&paths);
        assert_eq!(read, progress);
        assert_eq!(read.file("0"), None);
        assert_eq!(read.file("1"), Some(&place(1)));
        assert!(place(1).is_of(Some(5), Some(7)) && !place(1).is_of(Some(6), None));
        read.note(FilePlace {
            seconds: None,
            ..place(1)
        });
        assert_eq!(read.file("1"), None);
    }

    #[test]
    fn a_file_with_another_name_keeps_its_place() {
        let mut progress = Progress::default();
        let old = FilePlace {
            key: "old".into(),
            size: Some(5),
            date: Some(7),
            seconds: Some(90.0),
            ..FilePlace::default()
        };
        progress.note(old.clone());
        assert_eq!(progress.moved(5, Some(7)), Some(&old));
        assert_eq!(progress.moved(5, Some(8)), None);
        assert_eq!(progress.moved(5, None), None);
        // Seen to its end under the new name, so nothing is left of the old one.
        progress.note(FilePlace {
            key: "new".into(),
            seconds: None,
            ..old
        });
        assert_eq!(progress, Progress::default());
    }
}
