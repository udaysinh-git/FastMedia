use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;
use std::path::PathBuf;

use toml_edit::{Item, Table, Value};

use crate::schema::{self, Setting, SettingValue, Store};
use crate::{Paths, file};

const FILE: &str = "settings.toml";

/// The contents of `settings.toml`. Shared as an `Arc` and replaced as a whole after a change.
///
/// [`schema`](crate::schema) has all keys. Those that began as a field here still are one, and the
/// others are read by their key: `settings.is_on("browser.names")`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settings {
    /// "Open files in same or new window".
    pub open: OpenRule,
    pub appearance: Appearance,
    pub viewer: ViewerSettings,
    pub image: ImageSettings,
    pub browser: BrowserSettings,
    pub files: FileSettings,
    /// Keep the last folders, and where a film or book was left.
    pub history: History,
    pub audio_open: AudioOpen,
    pub storage: StorageSettings,
    pub playback: PlaybackSettings,
    pub subtitles: SubtitleSettings,
    pub slideshow: SlideshowSettings,
    pub model: ModelSettings,
    pub documents: DocumentSettings,
    pub cache: CacheSettings,
    pub remote: RemoteSettings,
    pub video: VideoSettings,
    pub transfers: TransferSettings,
    /// Settings without a field that differ from their defaults, by key.
    pub(crate) others: BTreeMap<&'static str, SettingValue>,
}

/// A value as the file writes it.
trait Field {
    /// Returns false and stays as it is when the value does not fit.
    fn read(&mut self, item: &Item) -> bool;
    fn write(&self) -> Value;
}

impl Settings {
    /// Reads the file. A missing file gives the defaults. A bad value gives its default and one
    /// line for the user with key and line number in the second result.
    pub fn load(paths: &Paths) -> (Self, Vec<String>) {
        match file::read(&paths.config.join(FILE)) {
            Ok(Some(text)) => Self::parse(&text),
            Ok(None) => (Self::default(), Vec::new()),
            Err(message) => (Self::default(), vec![message]),
        }
    }

    fn parse(text: &str) -> (Self, Vec<String>) {
        match file::parse(FILE, text) {
            Ok(document) => Self::from_table(&document, text),
            Err(message) => (Self::default(), vec![message]),
        }
    }

    /// Writes the values that differ from those in the file, and leaves everything else in it as
    /// it is. Fails when the file is not valid TOML.
    pub fn save(&self, paths: &Paths) -> io::Result<()> {
        file::edit(&paths.config.join(FILE), |root| {
            let old = Self::from_table(root, "").0.values();
            let new = self.values();
            for setting in in_the_file() {
                let value = new.get(setting.key);
                if value != old.get(setting.key) {
                    write(root, setting, value);
                }
            }
        })
    }

    /// Writes only the settings with these keys. Those with their default leave the file.
    pub fn save_keys(&self, paths: &Paths, keys: &[&str]) -> io::Result<()> {
        let values = self.values();
        file::edit(&paths.config.join(FILE), |root| {
            for setting in in_the_file().filter(|setting| keys.contains(&setting.key)) {
                write(root, setting, values.get(setting.key));
            }
        })
    }

    /// Makes the file when there is none, so that an editor can open it.
    pub fn create_file(paths: &Paths) -> io::Result<PathBuf> {
        let path = paths.config.join(FILE);
        file::edit(&path, |_| {})?;
        Ok(path)
    }

    /// The value of a setting of any kind.
    pub fn get(&self, setting: &Setting) -> SettingValue {
        let mut found = self.others.get(setting.key).cloned();
        if found.is_none() {
            self.clone().fields(&mut |section, key, field| {
                if setting.place() == (section, key) {
                    found = SettingValue::from_toml(&field.write());
                }
            });
        }
        found.unwrap_or_else(|| setting.default.value())
    }

    /// All settings of `settings.toml` with their values.
    pub fn values(&self) -> HashMap<&'static str, SettingValue> {
        let mut values: HashMap<_, _> = in_the_file()
            .map(|setting| (setting.key, setting.default.value()))
            .collect();
        self.clone().fields(&mut |section, key, field| {
            if let Some(value) = values.get_mut(&*format!("{section}.{key}"))
                && let Some(present) = SettingValue::from_toml(&field.write())
            {
                *value = present;
            }
        });
        values.extend(self.others.iter().map(|(key, value)| (*key, value.clone())));
        values
    }

    /// Returns false and changes nothing when the value does not fit.
    pub fn set(&mut self, setting: &Setting, value: &SettingValue) -> bool {
        let mut done = None;
        let item = Item::Value(value.to_toml());
        self.fields(&mut |section, key, field| {
            if setting.place() == (section, key) {
                done = Some(field.read(&item));
            }
        });
        done.unwrap_or_else(|| {
            let fits = setting.takes(value);
            if fits && *value == setting.default.value() {
                self.others.remove(setting.key);
            } else if fits {
                self.others.insert(setting.key, value.clone());
            }
            fits
        })
    }

    /// Where thumbnails and files from servers are kept. A folder of the user has other things in
    /// it, so ours get one of their own there.
    pub fn cache_folder(&self, paths: &Paths) -> PathBuf {
        match self.text("storage.folder") {
            folder if folder.is_empty() => paths.cache.clone(),
            folder => PathBuf::from(folder).join("FastMedia cache"),
        }
    }

    /// Of a setting that is on or off.
    pub fn is_on(&self, key: &str) -> bool {
        self.of(key) == Some(SettingValue::On(true))
    }

    /// Of a number.
    pub fn number(&self, key: &str) -> f64 {
        match self.of(key) {
            Some(SettingValue::Number(value)) => value,
            _ => 0.0,
        }
    }

    /// The name of a choice, a path or a text.
    pub fn text(&self, key: &str) -> String {
        match self.of(key) {
            Some(SettingValue::Text(text)) => text,
            _ => String::new(),
        }
    }

    /// Of a list, or the names with a tick.
    pub fn list(&self, key: &str) -> Vec<String> {
        match self.of(key) {
            Some(SettingValue::List(list)) => list,
            _ => Vec::new(),
        }
    }

    fn of(&self, key: &str) -> Option<SettingValue> {
        let setting = schema::find(key);
        debug_assert!(setting.is_some(), "no setting has the key {key}");
        setting.map(|setting| self.get(setting))
    }

    /// The keys that are fields.
    pub(crate) fn field_keys(&self) -> HashSet<String> {
        let mut keys = HashSet::new();
        self.clone().fields(&mut |section, key, _| {
            keys.insert(format!("{section}.{key}"));
        });
        keys
    }

    /// `text` is the source of the table, for the line numbers.
    fn from_table(root: &Table, text: &str) -> (Self, Vec<String>) {
        let mut settings = Self::default();
        let mut messages = Vec::new();
        settings.fields(&mut |section, key, field| {
            if let Some(item) = file::get(root, section, key)
                && !field.read(item)
            {
                let line = file::line(text, item.span());
                messages.push(format!(
                    "{FILE}, line {line}: {section}.{key} has a value that does not fit"
                ));
            }
        });
        let known = settings.field_keys();
        for setting in in_the_file().filter(|setting| !known.contains(setting.key)) {
            let (section, key) = setting.place();
            let Some(item) = file::get(root, section, key) else {
                continue;
            };
            match setting.read(item) {
                Some(value) if value == setting.default.value() => {}
                Some(value) => {
                    settings.others.insert(setting.key, value);
                }
                None => {
                    let line = file::line(text, item.span());
                    messages.push(format!(
                        "{FILE}, line {line}: {section}.{key} has a value that does not fit"
                    ));
                }
            }
        }
        (settings, messages)
    }

    /// The settings that are fields.
    fn fields(&mut self, see: &mut dyn FnMut(&str, &str, &mut dyn Field)) {
        let Self {
            open,
            appearance,
            viewer,
            image,
            browser,
            files,
            history,
            audio_open,
            storage,
            ..
        } = self;
        see("general", "open_files_in", open);
        see("general", "history", &mut history.0);
        see("appearance", "theme", &mut appearance.theme);
        see("appearance", "canvas", &mut appearance.canvas);
        see(
            "appearance",
            "ui_scale",
            &mut Ranged(&mut appearance.ui_scale, 0.75, 2.0),
        );
        see("appearance", "motion", &mut appearance.motion);
        see(
            "appearance",
            "motion_speed",
            &mut Ranged(&mut appearance.motion_speed, 0.5, 2.0),
        );
        see("viewer", "fit", &mut viewer.fit);
        see("viewer", "wrap_at_end", &mut viewer.wrap_at_end);
        see("viewer", "drag_to_close", &mut viewer.drag_to_close);
        see("image", "pixel_grid", &mut image.pixel_grid);
        see(
            "browser",
            "folder_thumbnails",
            &mut browser.folder_thumbnails,
        );
        see(
            "browser",
            "folder_thumbnails_remote",
            &mut browser.folder_thumbnails_remote,
        );
        see("browser", "watch", &mut browser.watch);
        see("browser", "other_files", &mut browser.other_files);
        see("browser", "badges", &mut browser.badges);
        see("browser", "hover_card", &mut browser.hover_card);
        see("browser", "tree_follows", &mut browser.tree_follows);
        see("browser", "folder_counts", &mut browser.folder_counts);
        see("browser", "cell", &mut browser.cell);
        see("browser", "raw_jpeg", &mut browser.raw_jpeg);
        see("browser", "hover_scrub", &mut browser.hover_scrub);
        see("browser", "remember_folders", &mut browser.remember_folders);
        see("browser", "start", &mut browser.start);
        see("files", "confirm_trash", &mut files.confirm_trash);
        see("files", "quote_paths", &mut files.quote_paths);
        see("files", "targets", &mut files.targets);
        see("files", "move_sidecars", &mut files.move_sidecars);
        see("files", "drop", &mut files.drop);
        see("audio", "open_in", audio_open);
        see("storage", "thumbnails_mb", &mut storage.thumbnails_mb);
        media::fields(self, see);
        remote::fields(self, see);
    }
}

/// Everything of the tables that stands in this file.
fn in_the_file() -> impl Iterator<Item = &'static Setting> {
    schema::all().filter(|setting| setting.store == Store::Settings)
}

/// A default has no line, so that a later change of it reaches the user.
fn write(root: &mut Table, setting: &Setting, value: Option<&SettingValue>) {
    let (section, key) = setting.place();
    match value.filter(|value| **value != setting.default.value()) {
        Some(value) => file::set(root, section, key, value.to_toml()),
        None => file::remove(root, section, key),
    }
}

impl Field for bool {
    fn read(&mut self, item: &Item) -> bool {
        item.as_bool().map(|value| *self = value).is_some()
    }

    fn write(&self) -> Value {
        (*self).into()
    }
}

/// A number with its least and greatest value.
struct Ranged<'a>(&'a mut f32, f32, f32);

impl Field for Ranged<'_> {
    fn read(&mut self, item: &Item) -> bool {
        let Self(target, least, most) = self;
        let whole = item.as_integer().map(|value| value as f64);
        match item.as_float().or(whole).map(|value| value as f32) {
            Some(value) if (*least..=*most).contains(&value) => {
                **target = value;
                true
            }
            _ => false,
        }
    }

    fn write(&self) -> Value {
        // The shortest text of the f32. A cast would write 0.9 as 0.8999999761581421.
        let text = self.0.to_string();
        text.parse().unwrap_or(f64::from(*self.0)).into()
    }
}

impl Field for u32 {
    fn read(&mut self, item: &Item) -> bool {
        let value = item.as_integer().and_then(|value| value.try_into().ok());
        value.map(|value| *self = value).is_some()
    }

    fn write(&self) -> Value {
        i64::from(*self).into()
    }
}

/// A list with anything but texts in it does not fit.
impl Field for Vec<String> {
    fn read(&mut self, item: &Item) -> bool {
        let texts = item.as_array().and_then(|array| {
            let texts = array.iter().map(|value| value.as_str().map(str::to_owned));
            texts.collect()
        });
        texts.map(|texts| *self = texts).is_some()
    }

    fn write(&self) -> Value {
        Value::Array(self.iter().map(String::as_str).collect())
    }
}

impl Field for Start {
    fn read(&mut self, item: &Item) -> bool {
        *self = match item.as_str() {
            Some("start_view") => Self::StartView,
            Some("last_folder") => Self::LastFolder,
            Some(folder) if !folder.is_empty() => Self::Folder(folder.into()),
            _ => return false,
        };
        true
    }

    fn write(&self) -> Value {
        match self {
            Self::StartView => "start_view".into(),
            Self::LastFolder => "last_folder".into(),
            Self::Folder(folder) => folder.as_str().into(),
        }
    }
}

macro_rules! choice {
    ($type:ident { $($variant:ident = $name:literal),+ $(,)? }) => {
        impl Field for $type {
            fn read(&mut self, item: &Item) -> bool {
                *self = match item.as_str() {
                    $(Some($name) => Self::$variant,)+
                    _ => return false,
                };
                true
            }

            fn write(&self) -> Value {
                match self {
                    $(Self::$variant => $name.into(),)+
                }
            }
        }
    };
}

// Behind the macro, which it uses.
mod media;
mod remote;

pub use media::{
    Adjust, AtEnd, AtFolderEnd, ColorFormat, CropBars, Deinterlace, DocumentSettings, FilmClick,
    FrameFormat, Loudness, ModelBackground, ModelSettings, ModelUnit, PlaybackSettings, Previews,
    RawDetail, RememberSpeed, Repeat, ShotSize, ShowSubtitles, SlideshowOrder, SlideshowSettings,
    SubtitleSearch, SubtitleSettings, ToneMapping, WhenPaging,
};
pub use remote::{
    CacheSettings, Conflict, RemoteSettings, ThumbsWithoutServer, TransferSettings, VideoSettings,
    VideoThumbs,
};

choice!(OpenRule {
    Automatic = "automatic",
    AlwaysNew = "new_window",
    AlwaysSame = "same_window",
});
choice!(ThemeChoice {
    System = "system",
    Dark = "dark",
    Light = "light",
});
choice!(CanvasColor {
    Theme = "theme",
    Black = "black",
    Dark = "dark",
    MidGrey = "mid_grey",
    Light = "light",
    White = "white",
});
choice!(Motion {
    System = "system",
    On = "on",
    Reduced = "reduced",
    Off = "off",
});
choice!(DefaultFit {
    Actual = "actual",
    Shrink = "shrink",
    All = "all",
    Fill = "fill",
    Width = "width",
    Height = "height",
});
choice!(FolderThumbs {
    Off = "off",
    Cover = "cover",
    Composed = "composed",
});
choice!(OtherFiles {
    System = "system",
    Ignore = "ignore",
});
choice!(CellShape {
    Whole = "whole",
    Square = "square",
});
choice!(RawJpeg {
    Together = "together",
    Apart = "apart",
    HideRaw = "hide_raw",
});
choice!(HoverScrub {
    Local = "local",
    Always = "always",
    Off = "off",
});
choice!(DropRule {
    System = "system",
    Copy = "copy",
    Move = "move",
    Ask = "ask",
});
choice!(AudioOpen {
    Bar = "bar",
    Viewer = "viewer",
});

/// Which window takes a file while the program runs.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum OpenRule {
    /// The table "Which mode opens" of the UI spec.
    #[default]
    Automatic,
    AlwaysNew,
    AlwaysSame,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Appearance {
    pub theme: ThemeChoice,
    pub canvas: CanvasColor,
    /// On top of the scale of the monitor, 0.75 to 2.
    pub ui_scale: f32,
    pub motion: Motion,
    /// 0.5 to 2.
    pub motion_speed: f32,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            theme: ThemeChoice::default(),
            canvas: CanvasColor::default(),
            ui_scale: 1.0,
            motion: Motion::default(),
            motion_speed: 1.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ThemeChoice {
    #[default]
    System,
    Dark,
    Light,
}

/// The order in which `Ctrl+Shift+B` goes through them.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum CanvasColor {
    #[default]
    Theme,
    Black,
    Dark,
    MidGrey,
    Light,
    White,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Motion {
    #[default]
    System,
    On,
    Reduced,
    Off,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ViewerSettings {
    pub fit: DefaultFit,
    /// A second press at the end of the folder goes on at the other end.
    pub wrap_at_end: bool,
    /// A picture that fits the window can be thrown down to go back to the grid.
    pub drag_to_close: bool,
    pub at_folder_end: AtFolderEnd,
}

impl Default for ViewerSettings {
    fn default() -> Self {
        Self {
            fit: DefaultFit::default(),
            wrap_at_end: true,
            drag_to_close: false,
            at_folder_end: AtFolderEnd::default(),
        }
    }
}

/// The modes of `fm_canvas::FitMode`, which this crate cannot name.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum DefaultFit {
    Actual,
    #[default]
    Shrink,
    All,
    Fill,
    Width,
    Height,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ImageSettings {
    /// From 800% on.
    pub pixel_grid: bool,
    /// A turned picture is written to its file without a question.
    pub auto_save_rotation: bool,
    pub play_animations: bool,
    pub color_format: ColorFormat,
    pub raw: RawDetail,
    /// 1 to 100.
    pub jpeg_quality: u32,
    /// Saved copies have no camera and no place.
    pub strip_private_data: bool,
}

impl Default for ImageSettings {
    fn default() -> Self {
        Self {
            pixel_grid: true,
            auto_save_rotation: false,
            play_animations: true,
            color_format: ColorFormat::default(),
            raw: RawDetail::default(),
            jpeg_quality: 92,
            strip_private_data: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct BrowserSettings {
    pub folder_thumbnails: FolderThumbs,
    /// Also for folders on servers.
    pub folder_thumbnails_remote: bool,
    /// New and deleted files appear by themselves.
    pub watch: bool,
    pub other_files: OtherFiles,
    /// Length and type beside the name.
    pub badges: bool,
    pub hover_card: bool,
    /// The folder on screen is open in the tree of the sidebar.
    pub tree_follows: bool,
    /// Number of items under the name of a folder.
    pub folder_counts: bool,
    pub cell: CellShape,
    pub raw_jpeg: RawJpeg,
    pub hover_scrub: HoverScrub,
    /// Each folder keeps its own size and order.
    pub remember_folders: bool,
    pub start: Start,
}

impl Default for BrowserSettings {
    fn default() -> Self {
        Self {
            folder_thumbnails: FolderThumbs::default(),
            folder_thumbnails_remote: true,
            watch: true,
            other_files: OtherFiles::default(),
            badges: true,
            hover_card: true,
            tree_follows: true,
            folder_counts: true,
            cell: CellShape::default(),
            raw_jpeg: RawJpeg::default(),
            hover_scrub: HoverScrub::default(),
            remember_folders: true,
            start: Start::default(),
        }
    }
}

/// What the cell of a folder shows.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum FolderThumbs {
    /// Only the sign of a folder.
    Off,
    /// A picture named cover, folder, poster or front.
    Cover,
    /// The same, or else the first pictures and films.
    #[default]
    Composed,
}

/// What a double click does with a file that no viewer shows.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum OtherFiles {
    /// Opens it in the program that the system has for it.
    #[default]
    System,
    Ignore,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum CellShape {
    #[default]
    Whole,
    /// Filled, with the edges cut off.
    Square,
}

/// A RAW file and a JPEG with the same name.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum RawJpeg {
    #[default]
    Together,
    Apart,
    HideRaw,
}

/// Where the pointer runs through the frames of a film.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum HoverScrub {
    /// Only for files of this computer.
    #[default]
    Local,
    Always,
    Off,
}

/// What a start without a file shows.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum Start {
    #[default]
    StartView,
    LastFolder,
    /// A path or the address of a server.
    Folder(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct FileSettings {
    pub confirm_trash: bool,
    pub confirm_remote_delete: bool,
    /// Copied paths stand in quotation marks.
    pub quote_paths: bool,
    /// The folders for copying and moving that the digits stand for, at most nine.
    pub targets: Vec<String>,
    /// Subtitles and notes go with their film or photo.
    pub move_sidecars: bool,
    pub drop: DropRule,
}

impl Default for FileSettings {
    fn default() -> Self {
        Self {
            confirm_trash: false,
            confirm_remote_delete: true,
            quote_paths: false,
            targets: Vec::new(),
            move_sidecars: true,
            drop: DropRule::default(),
        }
    }
}

/// What happens to files that are dropped on a folder.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum DropRule {
    /// Moves on one drive and copies to another.
    #[default]
    System,
    Copy,
    Move,
    Ask,
}

/// `general.history`, true unless the user says otherwise.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct History(pub bool);

impl Default for History {
    fn default() -> Self {
        Self(true)
    }
}

/// Where Enter on a song plays it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum AudioOpen {
    #[default]
    Bar,
    Viewer,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StorageSettings {
    pub thumbnails_mb: u32,
}

impl Default for StorageSettings {
    fn default() -> Self {
        Self {
            thumbnails_mb: 1024,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn a_bad_value_costs_only_itself() {
        let text = "version = 1\n[appearance]\nui_scale = 9.5\ntheme = \"light\"\n\
                    motion_speed = 2\n[viewer]\nfit = \"huge\"\nwrap_at_end = false\nlater = 1\n";
        let (settings, messages) = Settings::parse(text);
        assert_eq!(
            messages,
            [
                "settings.toml, line 3: appearance.ui_scale has a value that does not fit",
                "settings.toml, line 7: viewer.fit has a value that does not fit",
            ]
        );
        let mut expected = Settings::default();
        expected.appearance.theme = ThemeChoice::Light;
        expected.appearance.motion_speed = 2.0;
        expected.viewer.wrap_at_end = false;
        assert_eq!(settings, expected);
    }

    #[test]
    fn a_broken_file_gives_the_defaults_and_the_line() {
        let (settings, messages) = Settings::parse("[viewer]\nfit = \n");
        assert_eq!(settings, Settings::default());
        assert_eq!(messages.len(), 1);
        assert!(messages[0].starts_with("settings.toml, line 2: "));
    }

    #[test]
    fn saving_writes_only_what_has_changed() {
        let folder = tempfile::tempdir().unwrap();
        let paths = Paths {
            config: folder.path().to_owned(),
            ..Paths::default()
        };
        assert_eq!(Settings::load(&paths), (Settings::default(), Vec::new()));
        let path = folder.path().join(FILE);
        let text = "# by hand\n[viewer]\nfit = \"huge\"\n";
        fs::write(&path, text).unwrap();

        let mut settings = Settings::load(&paths).0;
        settings.appearance.ui_scale = 0.9;
        settings.open = OpenRule::AlwaysSame;
        settings.save(&paths).unwrap();
        let written = fs::read_to_string(&path).unwrap();
        assert!(written.starts_with(text), "{written}");
        assert!(written.contains("ui_scale = 0.9\n"), "{written}");
        assert!(!written.contains("theme"), "{written}");
        assert_eq!(Settings::load(&paths).0, settings);

        settings.open = OpenRule::Automatic;
        settings.browser.start = Start::Folder("D:\\Photos".into());
        settings.files.targets = vec!["/a \"b\"".into(), "/c".into()];
        settings.storage.thumbnails_mb = 200;
        settings.save(&paths).unwrap();
        assert_eq!(Settings::load(&paths).0, settings);
        let written = fs::read_to_string(&path).unwrap();
        assert!(!written.contains("open_files_in"), "{written}");
    }

    #[test]
    fn a_setting_without_a_field_goes_to_the_file_and_back() {
        let folder = tempfile::tempdir().unwrap();
        let paths = Paths {
            config: folder.path().to_owned(),
            ..Paths::default()
        };
        let path = folder.path().join(FILE);
        let text = "[viewer]\n# mine\nzoom_step = 900\nlater = 1\n[browser]\nnames = false\n";
        fs::write(&path, text).unwrap();
        let (mut settings, messages) = Settings::load(&paths);
        assert_eq!(
            messages,
            ["settings.toml, line 3: viewer.zoom_step has a value that does not fit"]
        );
        assert!(!settings.is_on("browser.names"));
        assert_eq!(settings.number("viewer.zoom_step"), 25.0);
        assert_eq!(settings.text("viewer.fit"), "shrink");

        let step = schema::find("viewer.zoom_step").unwrap();
        let names = schema::find("browser.names").unwrap();
        assert!(!settings.set(step, &SettingValue::On(true)));
        assert!(settings.set(step, &SettingValue::Number(40.0)));
        assert!(settings.set(names, &names.default.value()));
        settings.save_keys(&paths, &[step.key, names.key]).unwrap();
        let written = fs::read_to_string(&path).unwrap();
        assert!(
            written.contains("# mine\nzoom_step = 40\nlater = 1\n"),
            "{written}"
        );
        assert!(!written.contains("names"), "{written}");
        assert_eq!(Settings::load(&paths), (settings, Vec::new()));
    }
}
