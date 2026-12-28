//! Every setting of the program, declared once: `docs/research/10-settings.md`, section 4. The
//! file, the settings page and its search are made from these tables.
//!
//! A new setting needs one line in the table of its section and its texts in
//! `locales/en/settings.ftl`. Code reads it with [`Settings::is_on`], [`Settings::number`],
//! [`Settings::text`] or [`Settings::list`], or through a field of [`Settings`] when it has one.
//! Whoever makes the program follow a setting adds `.wired()` to its line.
//!
//! [`Settings`]: crate::Settings
//! [`Settings::is_on`]: crate::Settings::is_on
//! [`Settings::number`]: crate::Settings::number
//! [`Settings::text`]: crate::Settings::text
//! [`Settings::list`]: crate::Settings::list

use std::sync::LazyLock;

use toml_edit::{Item, Value};

mod advanced;
mod animation;
mod appearance;
mod browser;
mod documents;
mod files;
mod general;
mod input;
mod models;
mod performance;
mod pictures;
mod playback;
mod privacy;
mod servers;
mod storage;
mod viewer;

/// One page of settings.
#[derive(Debug)]
pub struct Section {
    /// Its title is the text `set-section-<name>`.
    pub name: &'static str,
    pub settings: &'static [Setting],
}

/// In the order of the page.
pub static SECTIONS: [Section; 16] = [
    section("general", general::ROWS),
    section("appearance", appearance::ROWS),
    section("animation", animation::ROWS),
    section("browser", browser::ROWS),
    section("viewer", viewer::ROWS),
    section("pictures", pictures::ROWS),
    section("playback", playback::ROWS),
    section("models", models::ROWS),
    section("documents", documents::ROWS),
    section("servers", servers::ROWS),
    section("files", files::ROWS),
    section("storage", storage::ROWS),
    section("privacy", privacy::ROWS),
    section("performance", performance::ROWS),
    section("input", input::ROWS),
    section("advanced", advanced::ROWS),
];

const fn section(name: &'static str, settings: &'static [Setting]) -> Section {
    Section { name, settings }
}

/// All settings, section by section.
pub fn all() -> impl Iterator<Item = &'static Setting> {
    SECTIONS.iter().flat_map(|section| section.settings)
}

/// The setting with this key, such as `viewer.fit`.
pub fn find(key: &str) -> Option<&'static Setting> {
    static SORTED: LazyLock<Vec<&'static Setting>> = LazyLock::new(|| {
        let mut sorted: Vec<_> = all().collect();
        sorted.sort_unstable_by_key(|setting| setting.key);
        sorted
    });
    let at = SORTED.binary_search_by_key(&key, |setting| setting.key);
    at.ok().and_then(|at| SORTED.get(at)).copied()
}

/// One setting.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Setting {
    /// Table and key in the file. Never changes.
    pub key: &'static str,
    pub kind: Kind,
    pub default: Initial,
    /// A group of rows begins here. Its title is the text `set-group-<group>`.
    pub group: Option<&'static str>,
    pub applies: Applies,
    pub store: Store,
    /// The program follows it. The others are kept for the feature that will read them, and the
    /// page says so.
    pub wired: bool,
    /// A folder can have another value of its own.
    pub per_place: bool,
    /// Does nothing while this other setting is off.
    pub needs: Option<&'static str>,
}

/// What values there are, and which control shows them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Toggle,
    /// One of a few names.
    Choice(&'static [&'static str], Look),
    /// One of a few names, or the path of a folder or file.
    Place {
        names: &'static [&'static str],
        file: bool,
    },
    /// Any of a few names.
    Ticks(&'static [&'static str]),
    Number {
        least: f64,
        most: f64,
        step: f64,
        unit: Unit,
        /// A field to type into and no line.
        typed: bool,
    },
    /// A few numbers that people want. The file may have others between the ends.
    Stops(&'static [f64], Unit),
    /// Empty for the usual one.
    Folder,
    File,
    Text,
    List {
        most: usize,
        /// The entries are chosen in the dialog of the system.
        folders: bool,
    },
}

/// How a choice is shown.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Look {
    Select,
    Segments,
    Swatches,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Unit {
    None,
    /// 1.0 is shown as 100%.
    Factor,
    /// 1.0 is shown as 1x.
    Times,
    Percent,
    Milliseconds,
    Seconds,
    Minutes,
    Days,
    Megabytes,
    Megapixels,
    Pixels,
    PixelsPerSecond,
    Degrees,
}

/// The value without a line in the file.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Initial {
    On(bool),
    Number(f64),
    Text(&'static str),
    List(&'static [&'static str]),
}

/// When a change is seen.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Applies {
    Now,
    NextFile,
    /// Stored thumbnails stay as they are.
    NewThumbnails,
    /// Open connections stay as they are.
    NewConnection,
    Restart,
}

/// The file that has the value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Store {
    /// `settings.toml`
    Settings,
    /// `state.toml`, where the browser keeps what the user did last.
    State,
    /// `keys.toml`
    Keys,
}

/// The value of a setting of any kind.
#[derive(Clone, Debug, PartialEq)]
pub enum SettingValue {
    On(bool),
    Number(f64),
    Text(String),
    List(Vec<String>),
}

impl Setting {
    /// Its title is the text with this id, the line below it that with `-about` behind it. Words
    /// for the search stand in `-words`.
    pub fn text_id(&self) -> String {
        format!("set-{}", self.key.replace(['.', '_'], "-"))
    }

    /// The text of a choice, or of a number that has a name such as "Never".
    pub fn choice_id(&self, name: &str) -> String {
        let name = match name.trim_start_matches('#') {
            "" => "usual".to_owned(),
            name => name.replace(['.', '_'], "-"),
        };
        format!("{}-{name}", self.text_id())
    }

    /// The table and the key in it.
    pub(crate) fn place(&self) -> (&'static str, &'static str) {
        self.key.split_once('.').unwrap_or(("", self.key))
    }

    /// The part of the value that fits this setting. `None` when nothing does.
    pub(crate) fn read(&self, item: &Item) -> Option<SettingValue> {
        let number = || {
            let whole = item.as_integer().map(|value| value as f64);
            item.as_float().or(whole)
        };
        let texts = || -> Option<Vec<String>> {
            let texts = item.as_array()?.iter();
            texts
                .map(|value| value.as_str().map(str::to_owned))
                .collect()
        };
        let value = match self.kind {
            Kind::Toggle => SettingValue::On(item.as_bool()?),
            Kind::Number { .. } | Kind::Stops(..) => SettingValue::Number(number()?),
            Kind::Choice(..) | Kind::Place { .. } | Kind::Folder | Kind::File | Kind::Text => {
                SettingValue::Text(item.as_str()?.to_owned())
            }
            Kind::Ticks(_) | Kind::List { .. } => SettingValue::List(texts()?),
        };
        self.takes(&value).then_some(value)
    }

    /// Whether the value is one of this setting.
    pub fn takes(&self, value: &SettingValue) -> bool {
        match (self.kind, value) {
            (Kind::Toggle, SettingValue::On(_))
            | (Kind::Folder | Kind::File | Kind::Text, SettingValue::Text(_)) => true,
            (Kind::Choice(names, _), SettingValue::Text(text)) => names.contains(&&**text),
            (Kind::Place { .. }, SettingValue::Text(text)) => !text.is_empty(),
            (Kind::Number { least, most, .. }, SettingValue::Number(value)) => {
                (least..=most).contains(value)
            }
            (Kind::Stops(stops, _), SettingValue::Number(value)) => {
                let least = stops.iter().copied().fold(f64::INFINITY, f64::min);
                let most = stops.iter().copied().fold(0.0, f64::max);
                (least..=most).contains(value)
            }
            (Kind::Ticks(names), SettingValue::List(list)) => {
                list.iter().all(|one| names.contains(&&**one))
            }
            (Kind::List { most, .. }, SettingValue::List(list)) => list.len() <= most,
            _ => false,
        }
    }
}

impl Initial {
    pub fn value(self) -> SettingValue {
        match self {
            Self::On(on) => SettingValue::On(on),
            Self::Number(value) => SettingValue::Number(value),
            Self::Text(text) => SettingValue::Text(text.to_owned()),
            Self::List(list) => {
                SettingValue::List(list.iter().map(|text| (*text).to_owned()).collect())
            }
        }
    }
}

impl SettingValue {
    /// From what the file has, whatever setting it belongs to.
    pub(crate) fn from_toml(value: &Value) -> Option<Self> {
        Some(match value {
            Value::Boolean(on) => Self::On(*on.value()),
            Value::Integer(value) => Self::Number(*value.value() as f64),
            Value::Float(value) => Self::Number(*value.value()),
            Value::String(text) => Self::Text(text.value().clone()),
            Value::Array(array) => {
                let texts = array.iter().map(|one| one.as_str().map(str::to_owned));
                Self::List(texts.collect::<Option<_>>()?)
            }
            _ => return None,
        })
    }

    pub(crate) fn to_toml(&self) -> Value {
        match self {
            Self::On(on) => (*on).into(),
            // The whole ones without a point, as people write them.
            Self::Number(value) if value.fract() == 0.0 && value.abs() < 1e15 => {
                (*value as i64).into()
            }
            Self::Number(value) => (*value).into(),
            Self::Text(text) => text.as_str().into(),
            Self::List(list) => Value::Array(list.iter().map(String::as_str).collect()),
        }
    }
}

/// As a line of the file has it.
impl std::fmt::Display for SettingValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.to_toml())
    }
}

const fn setting(key: &'static str, kind: Kind, default: Initial) -> Setting {
    Setting {
        key,
        kind,
        default,
        group: None,
        applies: Applies::Now,
        store: Store::Settings,
        wired: false,
        per_place: false,
        needs: None,
    }
}

const fn toggle(key: &'static str, on: bool) -> Setting {
    setting(key, Kind::Toggle, Initial::On(on))
}

/// A list of names in a menu, see [`Setting::look`].
const fn choice(
    key: &'static str,
    default: &'static str,
    names: &'static [&'static str],
) -> Setting {
    let kind = Kind::Choice(names, Look::Select);
    setting(key, kind, Initial::Text(default))
}

const fn place(
    key: &'static str,
    default: &'static str,
    names: &'static [&'static str],
    file: bool,
) -> Setting {
    let kind = Kind::Place { names, file };
    setting(key, kind, Initial::Text(default))
}

/// All of them are ticked at first.
const fn ticks(key: &'static str, names: &'static [&'static str]) -> Setting {
    setting(key, Kind::Ticks(names), Initial::List(names))
}

/// A value on a line.
const fn slider(
    key: &'static str,
    default: f64,
    [least, most]: [f64; 2],
    step: f64,
    unit: Unit,
) -> Setting {
    let kind = Kind::Number {
        least,
        most,
        step,
        unit,
        typed: false,
    };
    setting(key, kind, Initial::Number(default))
}

/// A field for a number.
const fn number(
    key: &'static str,
    default: f64,
    [least, most]: [f64; 2],
    step: f64,
    unit: Unit,
) -> Setting {
    let kind = Kind::Number {
        least,
        most,
        step,
        unit,
        typed: true,
    };
    setting(key, kind, Initial::Number(default))
}

const fn stops(key: &'static str, default: f64, stops: &'static [f64], unit: Unit) -> Setting {
    let kind = Kind::Stops(stops, unit);
    setting(key, kind, Initial::Number(default))
}

const fn text(key: &'static str, default: &'static str) -> Setting {
    setting(key, Kind::Text, Initial::Text(default))
}

const fn folder(key: &'static str) -> Setting {
    setting(key, Kind::Folder, Initial::Text(""))
}

const fn file(key: &'static str) -> Setting {
    setting(key, Kind::File, Initial::Text(""))
}

const fn list(key: &'static str, most: usize, folders: bool) -> Setting {
    setting(key, Kind::List { most, folders }, Initial::List(&[]))
}

impl Setting {
    const fn look(mut self, look: Look) -> Self {
        if let Kind::Choice(names, _) = self.kind {
            self.kind = Kind::Choice(names, look);
        }
        self
    }

    const fn group(mut self, group: &'static str) -> Self {
        self.group = Some(group);
        self
    }

    const fn applies(mut self, applies: Applies) -> Self {
        self.applies = applies;
        self
    }

    const fn store(mut self, store: Store) -> Self {
        self.store = store;
        self
    }

    const fn wired(mut self) -> Self {
        self.wired = true;
        self
    }

    const fn per_place(mut self) -> Self {
        self.per_place = true;
        self
    }

    const fn needs(mut self, key: &'static str) -> Self {
        self.needs = Some(key);
        self
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::Settings;

    #[test]
    fn each_setting_is_declared_once_and_takes_its_default() {
        let mut keys = HashSet::new();
        for setting in all() {
            let key = setting.key;
            assert!(keys.insert(key), "{key} exists twice");
            assert_eq!(key.split('.').count(), 2, "{key}");
            assert!(setting.takes(&setting.default.value()), "{key}");
            assert_eq!(find(key), Some(setting));
            if let Some(other) = setting.needs {
                let kind = find(other).map(|other| other.kind);
                assert!(
                    matches!(kind, Some(Kind::Toggle | Kind::Choice(..))),
                    "{key} needs {other}"
                );
            }
        }
        assert_eq!(find("viewer.nothing"), None);
    }

    /// The structs and the tables tell the same.
    #[test]
    fn the_fields_of_the_settings_agree_with_the_tables() {
        let settings = Settings::default();
        for key in settings.field_keys() {
            assert!(find(&key).is_some(), "{key} is in no table");
        }
        for setting in all().filter(|setting| setting.store == Store::Settings) {
            let key = setting.key;
            assert_eq!(settings.get(setting), setting.default.value(), "{key}");
            let mut wanted = Vec::new();
            match setting.kind {
                Kind::Toggle => wanted.extend([true, false].map(SettingValue::On)),
                Kind::Choice(names, _) => {
                    let names = names.iter();
                    wanted.extend(names.map(|name| SettingValue::Text((*name).into())));
                }
                Kind::Number { least, most, .. } => {
                    wanted.extend([least, most].map(SettingValue::Number));
                }
                Kind::Stops(stops, _) => {
                    wanted.extend(stops.iter().copied().map(SettingValue::Number));
                }
                Kind::Folder | Kind::File | Kind::Place { .. } => {
                    wanted.push(SettingValue::Text("D:\\a \"b\"".into()));
                }
                Kind::Text => wanted.push(SettingValue::Text("one".into())),
                Kind::List { .. } | Kind::Ticks(_) => wanted.push(SettingValue::List(vec![])),
            }
            for value in wanted {
                let mut settings = Settings::default();
                assert!(settings.set(setting, &value), "{key} refuses {value}");
                match (settings.get(setting), &value) {
                    // The structs have numbers of 32 bits.
                    (SettingValue::Number(got), SettingValue::Number(value)) => {
                        assert!((got - value).abs() < 1e-6, "{key}: {got} for {value}");
                    }
                    (got, value) => assert_eq!(got, *value, "{key}"),
                }
                assert!(settings.set(setting, &setting.default.value()), "{key}");
                assert_eq!(settings, Settings::default(), "{key}");
            }
        }
    }
}
