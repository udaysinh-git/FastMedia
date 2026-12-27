//! File names in a limited width: cut in the middle, with the extension always whole.

use std::collections::HashMap;
use std::hash::{BuildHasher, RandomState};
use std::sync::{Arc, Mutex, PoisonError};

use egui::{Color32, Context, Id};

use super::bidi::visual;
use crate::theme::TextStyle;

/// A name as it is drawn. Not for anything but the screen: the order of words can differ.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FittedName {
    pub text: Arc<str>,
    /// Something is missing, so a tooltip should show all of it.
    pub cut: bool,
}

/// Enough for every visible cell of a grid several times over.
const CACHED: usize = 4096;
/// A longer end of a name is no extension.
const LONGEST_EXTENSION: usize = 10;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct Key {
    style: TextStyle,
    /// In 1/64 of a pixel, so that noise in a layout does not fill the cache.
    width: u32,
    scale: u32,
    /// The widths change when weight 600 arrives.
    fonts: usize,
}

#[derive(Default)]
struct Cache {
    hasher: RandomState,
    names: HashMap<u64, (Box<str>, Key, FittedName)>,
}

/// Fits a file name into `width` logical pixels: `Lisbon at ni…0412.jpg`.
pub fn fit_name(ctx: &Context, name: &str, style: TextStyle, width: f32) -> FittedName {
    let key = Key {
        style,
        width: (width.max(0.0) * 64.0) as u32,
        scale: ctx.pixels_per_point().to_bits(),
        fonts: ctx.fonts(|fonts| fonts.definitions().font_data.len()),
    };
    let cache: Arc<Mutex<Cache>> = ctx.data_mut(|data| {
        let id = Id::unique("fm-ui names");
        Arc::clone(data.get_temp_mut_or_default(id))
    });
    let mut cache = cache.lock().unwrap_or_else(PoisonError::into_inner);
    let hash = cache.hasher.hash_one((name, &key));
    if let Some((known, for_key, fitted)) = cache.names.get(&hash)
        && **known == *name
        && *for_key == key
    {
        return fitted.clone();
    }
    let font = style.font();
    let fitted = fit(name, |text| {
        let galley = ctx.fonts_mut(|fonts| {
            fonts.layout_no_wrap(text.to_owned(), font.clone(), Color32::PLACEHOLDER)
        });
        galley.size().x <= width
    });
    if cache.names.len() >= CACHED {
        cache.names.clear();
    }
    cache.names.insert(hash, (name.into(), key, fitted.clone()));
    fitted
}

fn fit(name: &str, mut fits: impl FnMut(&str) -> bool) -> FittedName {
    // A line break or a tab in a name must not break the line.
    let name = name.replace(|c: char| c.is_control(), "?");
    let (stem, extension) = split_extension(&name);
    let whole = format!("{}{extension}", visual(stem));
    if fits(&whole) {
        return FittedName {
            text: whole.into(),
            cut: false,
        };
    }
    let clusters = clusters(stem);
    let with = |count: usize| {
        let tail = count / 3;
        let head: String = clusters[..count - tail].concat();
        let tail: String = clusters[clusters.len() - tail..].concat();
        let stem = format!("{}\u{2026}{}", head.trim_end(), tail.trim_start());
        format!("{}{extension}", visual(&stem))
    };
    // The largest count that fits. None may fit, then the extension is what remains.
    let (mut fitting, mut too_many) = (0, clusters.len());
    while fitting + 1 < too_many {
        let middle = fitting.midpoint(too_many);
        if fits(&with(middle)) {
            fitting = middle;
        } else {
            too_many = middle;
        }
    }
    FittedName {
        text: with(fitting).into(),
        cut: true,
    }
}

/// The extension with its point.
fn split_extension(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(at)
            if at > 0
                && name[at + 1..].len() <= LONGEST_EXTENSION
                && !name[at..].contains(char::is_whitespace) =>
        {
            name.split_at(at)
        }
        _ => (name, ""),
    }
}

/// Pieces that must stay whole: a letter with its marks, an emoji with its modifiers.
fn clusters(text: &str) -> Vec<&str> {
    let mut starts = Vec::new();
    let mut joined = false;
    for (at, c) in text.char_indices() {
        if !(joined || (at > 0 && is_mark(c))) {
            starts.push(at);
        }
        joined = c == '\u{200D}';
    }
    let ends = starts.iter().skip(1).copied().chain([text.len()]);
    let pieces = starts.iter().zip(ends);
    pieces.map(|(start, end)| &text[*start..end]).collect()
}

fn is_mark(c: char) -> bool {
    matches!(c,
        '\u{0300}'..='\u{036F}'
        | '\u{0483}'..='\u{0489}'
        | '\u{0591}'..='\u{05C7}'
        | '\u{0610}'..='\u{061A}'
        | '\u{064B}'..='\u{065F}'
        | '\u{0670}'
        | '\u{0900}'..='\u{0903}'
        | '\u{093A}'..='\u{094F}'
        | '\u{0951}'..='\u{0957}'
        | '\u{0962}'..='\u{0963}'
        | '\u{0E31}'
        | '\u{0E34}'..='\u{0E3A}'
        | '\u{0E47}'..='\u{0E4E}'
        | '\u{200C}'..='\u{200D}'
        | '\u{20D0}'..='\u{20FF}'
        | '\u{3099}'..='\u{309A}'
        | '\u{FE00}'..='\u{FE0F}'
        | '\u{1F3FB}'..='\u{1F3FF}'
        | '\u{E0020}'..='\u{E007F}'
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::install_bundled_fonts;

    fn letters(name: &str, count: usize) -> String {
        fit(name, |text| text.chars().count() <= count)
            .text
            .to_string()
    }

    #[test]
    fn the_extension_and_both_ends_stay() {
        assert_eq!(letters("DSC_0412.jpg", 12), "DSC_0412.jpg");
        assert_eq!(
            letters("Lisbon at night 0412.jpg", 17),
            "Lisbon a\u{2026}0412.jpg"
        );
        assert_eq!(letters("Lisbon at night 0412.jpg", 3), "\u{2026}.jpg");
        assert_eq!(letters("a long folder name", 9), "a long\u{2026}me");
    }

    #[test]
    fn what_is_an_extension() {
        assert_eq!(split_extension("a.tar.gz"), ("a.tar", ".gz"));
        assert_eq!(split_extension(".profile"), (".profile", ""));
        assert_eq!(split_extension("Dr. Who in town"), ("Dr. Who in town", ""));
        assert_eq!(
            split_extension("v1.averylongending"),
            ("v1.averylongending", "")
        );
    }

    #[test]
    fn marks_and_emoji_are_not_torn_apart() {
        assert_eq!(clusters("e\u{301}a"), ["e\u{301}", "a"]);
        let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
        assert_eq!(clusters(family), [family]);
        assert_eq!(clusters("\u{0915}\u{094D}x"), ["\u{0915}\u{094D}", "x"]);
        assert!(clusters("").is_empty());
    }

    #[test]
    fn a_line_break_in_a_name_is_no_line_break() {
        assert_eq!(letters("a\nb.png", 20), "a?b.png");
    }

    #[test]
    fn the_result_is_not_wider_than_asked() {
        let ctx = Context::default();
        install_bundled_fonts(&ctx);
        ctx.run_ui(Default::default(), |ui| {
            let name = "2025-03-14 Lisbon, Miradouro da Senhora do Monte, evening light.jpeg";
            for width in [60.0, 100.0, 200.0, 300.0] {
                // The second call reads the cache.
                for _ in 0..2 {
                    let fitted = fit_name(ui.ctx(), name, TextStyle::Small, width);
                    let galley = ui.painter().layout_no_wrap(
                        fitted.text.to_string(),
                        TextStyle::Small.font(),
                        Color32::WHITE,
                    );
                    assert!(galley.size().x <= width && galley.size().x > width - 20.0);
                    assert!(fitted.cut && fitted.text.ends_with(".jpeg"));
                }
            }
            assert!(!fit_name(ui.ctx(), name, TextStyle::Small, 900.0).cut);
        })
        .drop_without_applying_deltas();
    }
}
