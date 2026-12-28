//! Natural order: `img2` before `img10`, capitals make no difference.

/// Each name as bytes whose plain order is the natural order of the names.
///
/// Letters are lower case. A run of digits becomes `0`, its length and the digits, without the
/// zeros in front. The `0` keeps the place of digits among the other characters.
#[derive(Debug, Default)]
pub(crate) struct Keys {
    bytes: Vec<u8>,
    ends: Vec<usize>,
}

impl Keys {
    pub fn len(&self) -> usize {
        self.ends.len()
    }

    pub fn get(&self, slot: u32) -> &[u8] {
        let slot = slot as usize;
        let start = if slot == 0 { 0 } else { self.ends[slot - 1] };
        &self.bytes[start..self.ends[slot]]
    }

    /// Another name for a slot that is there. Mostly the key stays the same, and otherwise all
    /// that follow it move.
    pub fn set(&mut self, slot: u32, name: &str) {
        let mut new = Self::default();
        new.push(name);
        let old = self.get(slot).len();
        if self.get(slot) == new.bytes {
            return;
        }
        let end = self.ends[slot as usize];
        for end in &mut self.ends[slot as usize..] {
            *end = *end - old + new.bytes.len();
        }
        self.bytes.splice(end - old..end, new.bytes);
    }

    pub fn push(&mut self, name: &str) {
        let out = &mut self.bytes;
        let mut rest = name.as_bytes();
        while let Some(&first) = rest.first() {
            if first.is_ascii_digit() {
                let len = rest.iter().take_while(|b| b.is_ascii_digit()).count();
                let (digits, after) = rest.split_at(len);
                let zeros = digits.iter().take_while(|b| **b == b'0').count();
                push_number(out, &digits[zeros..]);
                rest = after;
            } else if first.is_ascii() {
                out.push(first.to_ascii_lowercase());
                rest = &rest[1..];
            } else {
                let at = name.len() - rest.len();
                let Some(c) = name[at..].chars().next() else {
                    break;
                };
                for lower in c.to_lowercase() {
                    out.extend(lower.encode_utf8(&mut [0; 4]).as_bytes());
                }
                rest = &rest[c.len_utf8()..];
            }
        }
        self.ends.push(out.len());
    }
}

fn push_number(out: &mut Vec<u8>, digits: &[u8]) {
    out.push(b'0');
    match u8::try_from(digits.len()) {
        Ok(len) if len < u8::MAX => out.push(len),
        _ => {
            out.push(u8::MAX);
            out.extend((digits.len() as u64).to_be_bytes());
        }
    }
    out.extend(digits);
}

/// Lower case the way the keys have it, for comparisons without case.
pub(crate) fn fold(text: &str) -> String {
    if text.is_ascii() {
        text.to_ascii_lowercase()
    } else {
        text.chars().flat_map(char::to_lowercase).collect()
    }
}

#[cfg(test)]
mod tests {
    use std::cmp::Ordering;

    use proptest::prelude::*;

    use super::*;

    fn compare(a: &str, b: &str) -> Ordering {
        let mut keys = Keys::default();
        keys.push(a);
        keys.push(b);
        keys.get(0).cmp(keys.get(1))
    }

    /// The slow way: walks both names side by side.
    fn reference(a: &str, b: &str) -> Ordering {
        let (a, b): (Vec<char>, Vec<char>) = (fold(a).chars().collect(), fold(b).chars().collect());
        let (mut i, mut j) = (0, 0);
        let number = |text: &[char], at: &mut usize| {
            let digits = text[*at..].iter().take_while(|c| c.is_ascii_digit());
            let digits: String = digits.collect();
            *at += digits.len();
            digits.trim_start_matches('0').to_owned()
        };
        loop {
            let order = match (a.get(i), b.get(j)) {
                (None, None) => return Ordering::Equal,
                (None, _) => return Ordering::Less,
                (_, None) => return Ordering::Greater,
                (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                    let (x, y) = (number(&a, &mut i), number(&b, &mut j));
                    x.len().cmp(&y.len()).then(x.cmp(&y))
                }
                (Some(x), Some(y)) => {
                    (i, j) = (i + 1, j + 1);
                    // Every number stands where `0` does.
                    let place = |c: char| if c.is_ascii_digit() { '0' } else { c };
                    place(*x).cmp(&place(*y))
                }
            };
            if order != Ordering::Equal {
                return order;
            }
        }
    }

    #[test]
    fn known_cases() {
        let sorted = [
            "",
            " a",
            "a (2).jpg",
            "a (10).jpg",
            "A.jpg",
            "a1.jpg",
            "a2.JPG",
            "a02b.jpg",
            "a10.jpg",
            "a18446744073709551616.jpg",
            "B.jpg",
            "ä.jpg",
            "Ö.jpg",
            "日本1.jpg",
            "日本12.jpg",
        ];
        for pair in sorted.windows(2) {
            assert_eq!(compare(pair[0], pair[1]), Ordering::Less, "{pair:?}");
            assert_eq!(reference(pair[0], pair[1]), Ordering::Less, "{pair:?}");
        }
        assert_eq!(compare("IMG_007", "img_7"), Ordering::Equal);
    }

    #[test]
    fn numbers_of_any_length() {
        let ones = |len: usize| "1".repeat(len);
        for len in [253, 254, 255, 256, 257, 511] {
            assert_eq!(compare(&ones(len), &ones(len + 1)), Ordering::Less, "{len}");
        }
    }

    #[test]
    fn a_key_can_be_replaced() {
        let names = ["b10.jpg", "", "Ä 7", "z"];
        for slot in 0..names.len() {
            for name in ["", "long name 12.jpg", names[slot]] {
                let (mut keys, mut expected) = (Keys::default(), Keys::default());
                names.iter().for_each(|name| keys.push(name));
                keys.set(slot as u32, name);
                for (at, old) in names.iter().enumerate() {
                    expected.push(if at == slot { name } else { old });
                }
                assert_eq!((keys.bytes, keys.ends), (expected.bytes, expected.ends));
            }
        }
    }

    proptest! {
        #[test]
        fn keys_agree_with_the_slow_comparison(
            a in "([a-cA-C]|[0-2]{1,3}|[ ._äÄéİK~]){0,8}",
            b in "([a-cA-C]|[0-2]{1,3}|[ ._äÄéİK~]){0,8}",
        ) {
            prop_assert_eq!(compare(&a, &b), reference(&a, &b));
        }

        #[test]
        fn any_text_agrees_too(a in "\\PC{0,12}", b in "\\PC{0,12}") {
            prop_assert_eq!(compare(&a, &b), reference(&a, &b));
        }
    }
}
