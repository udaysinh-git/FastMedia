//! The names of languages for the codes that films have.

use fm_ui::text;

/// The codes of three letters, where some languages have two, with that of two letters.
const CODES: [(&str, &str); 101] = [
    ("afr", "af"),
    ("amh", "am"),
    ("ara", "ar"),
    ("aze", "az"),
    ("bel", "be"),
    ("bul", "bg"),
    ("ben", "bn"),
    ("bos", "bs"),
    ("cat", "ca"),
    ("ces", "cs"),
    ("cze", "cs"),
    ("cym", "cy"),
    ("wel", "cy"),
    ("dan", "da"),
    ("deu", "de"),
    ("ger", "de"),
    ("ell", "el"),
    ("gre", "el"),
    ("eng", "en"),
    ("spa", "es"),
    ("est", "et"),
    ("eus", "eu"),
    ("baq", "eu"),
    ("fas", "fa"),
    ("per", "fa"),
    ("fin", "fi"),
    ("fra", "fr"),
    ("fre", "fr"),
    ("gle", "ga"),
    ("glg", "gl"),
    ("guj", "gu"),
    ("heb", "he"),
    ("hin", "hi"),
    ("hrv", "hr"),
    ("hun", "hu"),
    ("hye", "hy"),
    ("arm", "hy"),
    ("ind", "id"),
    ("isl", "is"),
    ("ice", "is"),
    ("ita", "it"),
    ("jpn", "ja"),
    ("kat", "ka"),
    ("geo", "ka"),
    ("kaz", "kk"),
    ("khm", "km"),
    ("kan", "kn"),
    ("kor", "ko"),
    ("kur", "ku"),
    ("lat", "la"),
    ("lao", "lo"),
    ("lit", "lt"),
    ("lav", "lv"),
    ("mkd", "mk"),
    ("mac", "mk"),
    ("mal", "ml"),
    ("mon", "mn"),
    ("mar", "mr"),
    ("msa", "ms"),
    ("may", "ms"),
    ("mya", "my"),
    ("bur", "my"),
    ("nep", "ne"),
    ("nld", "nl"),
    ("dut", "nl"),
    ("nor", "no"),
    ("nob", "no"),
    ("nno", "no"),
    ("nb", "no"),
    ("nn", "no"),
    ("pan", "pa"),
    ("pol", "pl"),
    ("por", "pt"),
    ("ron", "ro"),
    ("rum", "ro"),
    ("rus", "ru"),
    ("san", "sa"),
    ("sin", "si"),
    ("slk", "sk"),
    ("slo", "sk"),
    ("slv", "sl"),
    ("sqi", "sq"),
    ("alb", "sq"),
    ("srp", "sr"),
    ("swe", "sv"),
    ("swa", "sw"),
    ("tam", "ta"),
    ("tel", "te"),
    ("tha", "th"),
    ("tgl", "tl"),
    ("fil", "tl"),
    ("tur", "tr"),
    ("ukr", "uk"),
    ("urd", "ur"),
    ("uzb", "uz"),
    ("vie", "vi"),
    ("zho", "zh"),
    ("chi", "zh"),
    ("cmn", "zh"),
    ("yue", "zh"),
    ("zul", "zu"),
];

/// `eng` and `en` as `English`, `pt-BR` as `Portuguese (BR)`. An unknown code stays as it is, and
/// `None` stands for a track that names no language.
pub(super) fn language_name(code: &str) -> Option<String> {
    let code = code.trim();
    let (first, region) = match code.split_once(['-', '_']) {
        Some((first, region)) => (first, Some(region)),
        None => (code, None),
    };
    let first = first.to_ascii_lowercase();
    if matches!(first.as_str(), "" | "und") {
        return None;
    }
    let long = CODES.iter().find(|(long, _)| *long == first);
    let short = long.map_or(first.as_str(), |(_, short)| short);
    let Some(name) = text::lookup(&format!("language-{short}"), &[]) else {
        return Some(code.to_owned());
    };
    Some(match region {
        Some(region) => format!("{name} ({region})"),
        None => name,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_become_names() {
        for (code, name) in [
            ("eng", "English"),
            ("en", "English"),
            ("ger", "German"),
            ("deu", "German"),
            ("pt-BR", "Portuguese (BR)"),
            ("JPN", "Japanese"),
            ("tlh", "tlh"),
        ] {
            assert_eq!(language_name(code).as_deref(), Some(name));
        }
        assert_eq!(language_name("und"), None);
    }

    #[test]
    fn every_code_has_a_name() {
        for (long, short) in CODES {
            let name = text::lookup(&format!("language-{short}"), &[]);
            assert!(name.is_some(), "{long}");
        }
    }
}
