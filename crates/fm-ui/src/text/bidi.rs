//! The order of words in names that run from right to left.
//!
//! egui shapes a word of such a script correctly but puts all words from left to right. This puts
//! the words of each stretch in the opposite order, which gives the right picture for a line that
//! starts at the left. For drawing only: the result is not the name.

use std::borrow::Cow;

#[derive(Clone, Copy, Eq, PartialEq)]
enum Class {
    Left,
    Right,
    Digit,
    Neutral,
}

fn class(c: char) -> Class {
    match c {
        // Hebrew, Arabic, Syriac, Thaana, N'Ko and the forms for old encodings, without digits.
        '\u{0660}'..='\u{0669}' | '\u{06F0}'..='\u{06F9}' => Class::Digit,
        '\u{0590}'..='\u{08FF}'
        | '\u{FB1D}'..='\u{FDFF}'
        | '\u{FE70}'..='\u{FEFE}'
        | '\u{10800}'..='\u{10FFF}'
        | '\u{1E800}'..='\u{1EFFF}' => Class::Right,
        c if c.is_ascii_digit() => Class::Digit,
        c if c.is_alphanumeric() => Class::Left,
        _ => Class::Neutral,
    }
}

/// The text with its words in the order in which they stand on the screen.
pub(super) fn visual(text: &str) -> Cow<'_, str> {
    if !text.chars().any(|c| class(c) == Class::Right) {
        return Cow::Borrowed(text);
    }
    let mut shown = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(|c| class(c) == Class::Right) {
        shown.push_str(&rest[..start]);
        rest = &rest[start..];
        // Up to the last letter or digit before a letter of the other direction.
        let mut end = 0;
        for (at, c) in rest.char_indices() {
            match class(c) {
                Class::Left => break,
                Class::Right | Class::Digit => end = at + c.len_utf8(),
                Class::Neutral => {}
            }
        }
        end += closing(&rest[..end], &rest[end..]);
        for word in words(&rest[..end]).into_iter().rev() {
            let mut chars = word.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) => shown.push(mirrored(c)),
                _ => shown.push_str(word),
            }
        }
        rest = &rest[end..];
    }
    shown.push_str(rest);
    Cow::Owned(shown)
}

/// Length of the brackets behind a stretch that close one of its own.
fn closing(stretch: &str, after: &str) -> usize {
    let count = |brackets: &str| stretch.chars().filter(|c| brackets.contains(*c)).count();
    let open = count("([{<").saturating_sub(count(")]}>"));
    let brackets = after.chars().take_while(|c| ")]}>".contains(*c));
    brackets.take(open).map(char::len_utf8).sum()
}

/// Letters that belong together, numbers with the marks inside them, and single other characters.
fn words(text: &str) -> Vec<&str> {
    let mut words = Vec::new();
    let mut start = 0;
    let mut previous = None;
    for (at, c) in text.char_indices() {
        let this = class(c);
        let after = &text[at + c.len_utf8()..];
        let in_number = previous == Some(Class::Digit)
            && ".,:/-".contains(c)
            && after.chars().next().map(class) == Some(Class::Digit);
        let this = if in_number { Class::Digit } else { this };
        if at > start && (previous != Some(this) || this == Class::Neutral) {
            words.push(&text[start..at]);
            start = at;
        }
        previous = Some(this);
    }
    words.push(&text[start..]);
    words
}

fn mirrored(c: char) -> char {
    match c {
        '(' => ')',
        ')' => '(',
        '[' => ']',
        ']' => '[',
        '{' => '}',
        '}' => '{',
        '<' => '>',
        '>' => '<',
        c => c,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Hebrew letters: alef, bet, gimel. Written as escapes because editors reorder them too.
    const AB: &str = "\u{5D0}\u{5D1}";
    const G: &str = "\u{5D2}";

    #[test]
    fn left_to_right_text_is_untouched() {
        assert!(matches!(visual("IMG (2) - 0412"), Cow::Borrowed(_)));
    }

    #[test]
    fn words_change_places_and_numbers_stay_whole() {
        assert_eq!(visual(&format!("{AB} {G}")), format!("{G} {AB}"));
        assert_eq!(visual(&format!("{AB} 2025-03")), format!("2025-03 {AB}"));
        assert_eq!(visual(&format!("{AB} ({G})")), format!("({G}) {AB}"));
    }

    #[test]
    fn text_around_a_stretch_keeps_its_place() {
        assert_eq!(
            visual(&format!("IMG {AB} {G} final")),
            format!("IMG {G} {AB} final")
        );
    }
}
