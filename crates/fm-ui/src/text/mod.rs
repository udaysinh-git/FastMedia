//! Texts of the interface from `locales/<language>/<area>.ftl`, and the formats of numbers.
//!
//! English is part of the program. Another language is loaded after the first frame with
//! [`load`], and English fills the gaps.

mod bidi;
mod format;
mod ids;
mod name;

use std::borrow::Cow;
use std::fs;
use std::io;
use std::path::Path;
use std::sync::{Arc, LazyLock, RwLock};

use fluent_bundle::concurrent::FluentBundle;
use fluent_bundle::{FluentArgs, FluentResource};
use fluent_langneg::{NegotiationStrategy, negotiate_languages};
use unic_langid::LanguageIdentifier;

pub use fluent_bundle::FluentValue as Value;
pub(crate) use format::decimal_mark;
pub use format::{counter, dimensions, duration, file_size, set_decimal_mark};
pub use name::{FittedName, fit_name};

type Bundle = FluentBundle<FluentResource>;

/// The id of a message in the language files, such as `viewer-last-item`. Not a text to show.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct TextId(pub &'static str);

impl TextId {
    /// The text in the language of the user.
    pub fn text(self) -> String {
        format(self.0, &[])
    }
}

/// The text of an id in the language of the user, with its arguments:
/// `t!("kit-counter", position = 37, total = 412)`. An unknown id or a wrong argument does not
/// compile. After a change in `locales/en/` run `cargo xtask gen-text`.
#[macro_export]
macro_rules! t {
    ($id:literal $(, $name:ident = $value:expr)* $(,)?) => {{
        const _: () = $crate::text::check($id, &[$(stringify!($name)),*]);
        $crate::text::format($id, &[$((stringify!($name), $crate::text::Value::from($value))),*])
    }};
}

/// A [`TextId`] that exists, checked while compiling.
#[macro_export]
macro_rules! text_id {
    ($id:literal) => {{
        const ID: $crate::text::TextId = {
            $crate::text::check($id, &[]);
            $crate::text::TextId($id)
        };
        ID
    }};
}

/// For the macros [`t!`](crate::t) and [`text_id!`](crate::text_id).
#[doc(hidden)]
pub const fn check(id: &str, arguments: &[&str]) {
    let mut at = 0;
    while at < ids::IDS.len() {
        let (known, wanted) = ids::IDS[at];
        if equal(known, id) {
            assert!(
                arguments.len() == wanted.len(),
                "the text has other arguments"
            );
            let mut argument = 0;
            while argument < arguments.len() {
                assert!(
                    contains(wanted, arguments[argument]),
                    "the text has other arguments"
                );
                argument += 1;
            }
            return;
        }
        at += 1;
    }
    panic!("no such text in locales/en, or `cargo xtask gen-text` is missing");
}

const fn contains(names: &[&str], name: &str) -> bool {
    let mut at = 0;
    while at < names.len() {
        if equal(names[at], name) {
            return true;
        }
        at += 1;
    }
    false
}

const fn equal(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut at = 0;
    while at < a.len() {
        if a[at] != b[at] {
            return false;
        }
        at += 1;
    }
    true
}

const ENGLISH_NAME: &str = "en";

static ENGLISH: LazyLock<Bundle> = LazyLock::new(|| {
    let sources = ids::ENGLISH.iter().map(|source| (*source).to_owned());
    bundle(ENGLISH_NAME, sources)
});

static OTHER: RwLock<Option<Arc<Bundle>>> = RwLock::new(None);

/// The text of an id. [`t!`](crate::t) checks the id, this is for ids that are put together, such
/// as `cmd-nav-next`. A text that does not exist gives its id.
pub fn format(id: &str, arguments: &[(&str, Value<'_>)]) -> String {
    lookup(id, arguments).unwrap_or_else(|| {
        tracing::error!("no text has the id {id}");
        id.to_owned()
    })
}

/// Like [`format`], with `None` for a text that does not exist.
pub fn lookup(id: &str, arguments: &[(&str, Value<'_>)]) -> Option<String> {
    let other = OTHER.read().map(|other| other.clone()).unwrap_or_default();
    if let Some(text) = other.and_then(|bundle| message(&bundle, id, arguments)) {
        return Some(text);
    }
    message(&ENGLISH, id, arguments)
}

fn message(bundle: &Bundle, id: &str, arguments: &[(&str, Value<'_>)]) -> Option<String> {
    let pattern = bundle.get_message(id)?.value()?;
    let arguments: FluentArgs<'_> = arguments
        .iter()
        .map(|(name, value)| (*name, value.clone()))
        .collect();
    let mut errors = Vec::new();
    let text = bundle.format_pattern(pattern, Some(&arguments), &mut errors);
    if !errors.is_empty() {
        tracing::warn!("text {id}: {errors:?}");
    }
    Some(text.into_owned())
}

fn bundle(language: &str, sources: impl Iterator<Item = String>) -> Bundle {
    let language: LanguageIdentifier = language.parse().unwrap_or_default();
    let mut bundle = Bundle::new_concurrent(vec![language]);
    // The marks round each argument have no use before egui knows two directions.
    bundle.set_use_isolating(false);
    for source in sources {
        let resource = FluentResource::try_new(source).unwrap_or_else(|(resource, errors)| {
            tracing::warn!("a language file has errors: {errors:?}");
            resource
        });
        if let Err(errors) = bundle.add_resource(resource) {
            tracing::warn!("a language file repeats ids: {errors:?}");
        }
    }
    bundle
}

/// Loads the language that fits best from `folder`, which has one folder for each. `wanted` is the
/// setting, without it the languages of the system count. Reads files, so call it on a worker
/// thread after the first frame, and run a pass of egui afterwards. Returns the language in use.
pub fn load(folder: &Path, wanted: Option<&str>) -> io::Result<String> {
    let mut available = vec![ENGLISH_NAME.to_owned()];
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        if entry.path().is_dir() {
            available.extend(entry.file_name().into_string());
        }
    }
    let best = match wanted {
        Some(wanted) => choose(&[wanted.to_owned()], &available),
        None => choose(&sys_locale::get_locales().collect::<Vec<_>>(), &available),
    };
    let other = if best == ENGLISH_NAME {
        None
    } else {
        let mut sources = Vec::new();
        for entry in fs::read_dir(folder.join(&best))? {
            let path = entry?.path();
            if path.extension().is_some_and(|name| name == "ftl") {
                sources.push(fs::read_to_string(path)?);
            }
        }
        Some(Arc::new(bundle(&best, sources.into_iter())))
    };
    set_other(other);
    Ok(best)
}

/// The first of the wanted languages that is available, or English.
fn choose(wanted: &[String], available: &[String]) -> String {
    // The crate that compares languages and the one that formats texts each have their own type.
    let parse = |names: &[String]| -> Vec<fluent_langneg::LanguageIdentifier> {
        names.iter().filter_map(|name| name.parse().ok()).collect()
    };
    let (wanted, known) = (parse(wanted), parse(available));
    let best = negotiate_languages(&wanted, &known, None, NegotiationStrategy::Lookup);
    let name = best.first().map(|best| best.to_string());
    let folder = available.iter().find(|folder| {
        name.as_ref()
            .is_some_and(|name| name.eq_ignore_ascii_case(folder))
    });
    folder.map_or(ENGLISH_NAME, String::as_str).to_owned()
}

/// The developer language `xx`: English with every text 40% longer, to find labels that are cut.
pub fn use_test_language() {
    let sources = ids::ENGLISH.iter().map(|source| (*source).to_owned());
    let mut bundle = bundle(ENGLISH_NAME, sources);
    bundle.set_transform(Some(|text| Cow::Owned(lengthen(text))));
    set_other(Some(Arc::new(bundle)));
}

/// A text as the test language shows it.
pub fn lengthen(text: &str) -> String {
    let letters = text.chars().filter(|c| c.is_alphabetic()).count();
    if letters < 2 {
        return text.to_owned();
    }
    let more = (text.chars().count() * 2).div_ceil(5);
    let end = text.trim_end();
    let mut long = end.to_owned();
    long.extend("oxoxo".chars().cycle().take(more));
    long.push_str(&text[end.len()..]);
    long
}

fn set_other(bundle: Option<Arc<Bundle>>) {
    match OTHER.write() {
        Ok(mut other) => *other = bundle,
        Err(poisoned) => *poisoned.into_inner() = bundle,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_filled_in() {
        assert_eq!(t!("kit-counter", position = 37, total = 412), "37 / 412");
        assert_eq!(t!("kit-dismiss"), "Dismiss");
        assert_eq!(text_id!("kit-dismiss").text(), "Dismiss");
    }

    #[test]
    fn an_unknown_id_shows_itself() {
        assert_eq!(lookup("no-such-text", &[]), None);
        assert_eq!(format("no-such-text", &[]), "no-such-text");
    }

    #[test]
    fn every_english_text_can_be_read() {
        for (id, _) in ids::IDS {
            assert!(ENGLISH.get_message(id).is_some(), "{id}");
        }
    }

    #[test]
    fn the_test_language_is_longer() {
        assert_eq!(lengthen("Open folder"), "Open folderoxoxo");
        assert_eq!(lengthen(" / "), " / ");
        assert_eq!(lengthen("Save "), "Saveox ");
    }

    /// One test for both, since the language belongs to the process.
    #[test]
    fn another_language_is_loaded_and_english_fills_the_gaps() {
        let folder = std::env::temp_dir().join(format!("fm-ui-text-{}", std::process::id()));
        fs::create_dir_all(folder.join("de")).unwrap();
        fs::write(folder.join("de/kit.ftl"), "kit-dismiss = Ausblenden\n").unwrap();
        let loaded = load(&folder, Some("de-AT")).unwrap();
        let shown = t!("kit-dismiss");
        let gap = t!("kit-counter", position = 1, total = 2);
        let back = load(&folder, Some("fr")).unwrap();
        fs::remove_dir_all(&folder).unwrap();
        assert_eq!(loaded, "de");
        assert_eq!((shown.as_str(), gap.as_str()), ("Ausblenden", "1 / 2"));
        assert_eq!(back, "en");
        assert_eq!(t!("kit-dismiss"), "Dismiss");
    }
}
