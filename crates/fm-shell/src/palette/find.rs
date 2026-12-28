//! Whether a typed text means a title, and how well. Upper case and accents do not count. Typing
//! mistakes are not guessed.

use std::ops::Range;

/// Parts of a title between which other letters stand.
const GAPS: usize = 3;
/// Fewer letters are in half of all titles in some order.
const LOOSE: usize = 3;

/// How one typed word was found, the best first.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum Rank {
    Whole,
    /// The title begins with it.
    Start,
    /// A word of the title does.
    Word,
    /// The first letters of words that follow each other.
    Initials,
    /// In the other words of a command, which nobody sees.
    Other,
    /// The letters stand in the title in this order.
    Letters,
}

/// A text that is ready to be searched.
#[derive(Clone, Debug, Default)]
pub(super) struct Folded {
    letters: Vec<char>,
    /// The bytes of the original that each letter stands for.
    bytes: Vec<(u32, u32)>,
    /// The letters that begin a word.
    starts: Vec<usize>,
}

/// How a title was found, and the bytes of it that were.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Found {
    /// That of the worst word, then the sum of all.
    pub rank: (Rank, u32),
    pub lit: Vec<Range<usize>>,
}

/// The typed text.
#[derive(Clone, Debug, Default)]
pub(super) struct Typed {
    words: Vec<Vec<char>>,
    /// With single spaces.
    whole: Vec<char>,
}

impl Typed {
    pub fn new(text: &str) -> Self {
        let words: Vec<Vec<char>> = text
            .split_whitespace()
            .map(|word| word.chars().flat_map(folded).collect::<Vec<_>>())
            .filter(|word| !word.is_empty())
            .collect();
        Self {
            whole: words.join(&' '),
            words,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }
}

impl Folded {
    pub fn new(text: &str) -> Self {
        let mut all = Self::default();
        let mut inside = false;
        for (at, sign) in text.char_indices() {
            let is_word = sign.is_alphanumeric();
            if is_word && !inside {
                all.starts.push(all.letters.len());
            }
            inside = is_word;
            let bytes = (at as u32, (at + sign.len_utf8()) as u32);
            for letter in folded(sign) {
                all.letters.push(letter);
                all.bytes.push(bytes);
            }
        }
        all
    }

    fn has_at(&self, at: usize, word: &[char]) -> bool {
        self.letters
            .get(at..)
            .is_some_and(|rest| rest.starts_with(word))
    }

    /// The letters that `word` has found.
    fn word(&self, word: &[char]) -> Option<(Rank, Vec<usize>)> {
        let run = |start: usize| (start..start + word.len()).collect::<Vec<_>>();
        if self.letters == word {
            return Some((Rank::Whole, run(0)));
        }
        if self.has_at(0, word) {
            return Some((Rank::Start, run(0)));
        }
        let mut starts = self.starts.iter();
        if let Some(start) = starts.find(|start| self.has_at(**start, word)) {
            return Some((Rank::Word, run(*start)));
        }
        if word.len() > 1 {
            let firsts: Vec<char> = self
                .starts
                .iter()
                .filter_map(|start| self.letters.get(*start).copied())
                .collect();
            let mut places = firsts.windows(word.len());
            if let Some(first) = places.position(|firsts| firsts == word) {
                let hits = self.starts.iter().skip(first).take(word.len());
                return Some((Rank::Initials, hits.copied().collect()));
            }
        }
        if word.len() < LOOSE {
            return None;
        }
        let mut starts = self.starts.iter();
        starts.find_map(|start| Some((Rank::Letters, self.loose(*start, word)?)))
    }

    /// The letters in their order from here on, with few gaps between them.
    fn loose(&self, start: usize, word: &[char]) -> Option<Vec<usize>> {
        let mut hits: Vec<usize> = Vec::with_capacity(word.len());
        let mut gaps = 0;
        let mut at = start;
        for (index, letter) in word.iter().enumerate() {
            let found = at
                + self
                    .letters
                    .get(at..)?
                    .iter()
                    .position(|known| known == letter)?;
            if index == 0 && found != start {
                return None;
            }
            gaps += usize::from(index > 0 && found != at);
            hits.push(found);
            at = found + 1;
        }
        (gaps <= GAPS).then_some(hits)
    }

    /// `None` when a typed word is neither here nor in `others`.
    pub fn find(&self, typed: &Typed, others: Option<&Self>) -> Option<Found> {
        if let Some((rank, hits)) = self.word(&typed.whole)
            && rank <= Rank::Word
        {
            return Some(self.found((rank, rank as u32), hits));
        }
        let mut worst = Rank::Whole;
        let (mut sum, mut hits) = (0, Vec::new());
        for word in &typed.words {
            let own = self.word(word);
            let is_loose = |found: &(Rank, _)| found.0 == Rank::Letters;
            let (rank, found) = match own.filter(|found| !is_loose(found)) {
                Some(found) => found,
                None => match others.and_then(|others| others.word(word)) {
                    Some((rank, _)) if rank <= Rank::Word => (Rank::Other, Vec::new()),
                    _ => self.word(word)?,
                },
            };
            worst = worst.max(rank);
            sum += rank as u32;
            hits.extend(found);
        }
        // Two words that are the whole title in another order are not the whole title.
        if typed.words.len() > 1 {
            worst = worst.max(Rank::Word);
        }
        Some(self.found((worst, sum), hits))
    }

    fn found(&self, rank: (Rank, u32), mut hits: Vec<usize>) -> Found {
        hits.sort_unstable();
        hits.dedup();
        let mut lit: Vec<Range<usize>> = Vec::new();
        for (start, end) in hits.iter().filter_map(|hit| self.bytes.get(*hit)) {
            let (start, end) = (*start as usize, *end as usize);
            match lit.last_mut() {
                Some(last) if last.end >= start => last.end = last.end.max(end),
                _ => lit.push(start..end),
            }
        }
        Found { rank, lit }
    }
}

/// In lower case and without the usual accents of Latin letters.
fn folded(sign: char) -> impl Iterator<Item = char> {
    let lower = sign.to_lowercase();
    lower.flat_map(|sign| {
        let plain = match sign {
            _ if sign.is_ascii() => return [Some(sign), None].into_iter().flatten(),
            'ß' => return [Some('s'), Some('s')].into_iter().flatten(),
            'æ' => return [Some('a'), Some('e')].into_iter().flatten(),
            'œ' => return [Some('o'), Some('e')].into_iter().flatten(),
            // The dot that is left of a capital with a dot, and accents of their own.
            '\u{300}'..='\u{36f}' => return [None, None].into_iter().flatten(),
            'à'..='å' | 'ā' | 'ă' | 'ą' => 'a',
            'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => 'c',
            'ď' | 'đ' | 'ð' => 'd',
            'è'..='ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => 'e',
            'ĝ' | 'ğ' | 'ġ' | 'ģ' => 'g',
            'ĥ' | 'ħ' => 'h',
            'ì'..='ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => 'i',
            'ĵ' => 'j',
            'ķ' => 'k',
            'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' => 'l',
            'ñ' | 'ń' | 'ņ' | 'ň' => 'n',
            'ò'..='ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => 'o',
            'ŕ' | 'ŗ' | 'ř' => 'r',
            'ś' | 'ŝ' | 'ş' | 'š' | 'ș' => 's',
            'ţ' | 'ť' | 'ŧ' | 'ț' => 't',
            'ù'..='ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => 'u',
            'ŵ' => 'w',
            'ý' | 'ÿ' | 'ŷ' => 'y',
            'ź' | 'ż' | 'ž' => 'z',
            other => other,
        };
        [Some(plain), None].into_iter().flatten()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(title: &str, typed: &str) -> Option<(Rank, String)> {
        let found = Folded::new(title).find(&Typed::new(typed), None)?;
        let lit = found.lit.into_iter().map(|range| title[range].to_owned());
        Some((found.rank.0, lit.collect::<Vec<_>>().join("|")))
    }

    fn some(rank: Rank, lit: &str) -> Option<(Rank, String)> {
        Some((rank, lit.to_owned()))
    }

    #[test]
    fn the_ways_to_find_a_title() {
        let title = "Next subtitle file";
        assert_eq!(find("Zoom in", "ZOOM in"), some(Rank::Whole, "Zoom in"));
        assert_eq!(find(title, "next s"), some(Rank::Start, "Next s"));
        assert_eq!(find(title, "sub"), some(Rank::Word, "sub"));
        assert_eq!(find(title, "file sub"), some(Rank::Word, "sub|file"));
        assert_eq!(find(title, "nsf"), some(Rank::Initials, "N|s|f"));
        assert_eq!(find(title, "sbtl"), some(Rank::Letters, "s|bt|l"));
        assert_eq!(find(title, "subx"), None);
        assert_eq!(find(title, "ext"), None);
        assert_eq!(find(title, "sub zoom"), None);
    }

    #[test]
    fn accents_do_not_count() {
        assert_eq!(find("Größe", "grosse"), some(Rank::Whole, "Größe"));
        assert_eq!(find("Übersicht", "uber"), some(Rank::Start, "Über"));
        assert_eq!(find("Reload", "ré"), some(Rank::Start, "Re"));
    }

    #[test]
    fn other_words_come_before_loose_letters() {
        let others = Folded::new("delete remove recycle bin");
        let title = Folded::new("Move to the trash");
        let find = |typed: &str| title.find(&Typed::new(typed), Some(&others));
        assert_eq!(find("bin").map(|found| found.rank.0), Some(Rank::Other));
        let lit = find("trash bin").map(|found| found.lit).unwrap_or_default();
        assert_eq!(lit.first(), Some(&(12..17)));
        assert_eq!(find("bon"), None);
    }
}
