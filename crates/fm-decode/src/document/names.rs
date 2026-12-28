//! Which members of an archive are pages, and their order.

use fm_core::{FormatId, MediaKind};

/// A picture by its name that no system has put there for itself.
pub fn is_page(name: &str) -> bool {
    let mut parts = name.rsplit(['/', '\\']);
    let file = parts.next().unwrap_or_default();
    // This leaves out the `._` files of macOS as well.
    !file.starts_with('.')
        && !parts.any(|folder| folder.eq_ignore_ascii_case("__MACOSX"))
        && FormatId::from_name(file).is_some_and(|format| format.kind() == MediaKind::Image)
}

/// Bytes whose plain order is the natural one: `p2` before `p10`, without regard to capitals, and
/// the files of a folder before those of a folder with a longer name.
pub fn order(name: &str) -> Vec<u8> {
    let mut key = Vec::with_capacity(name.len() + 8);
    let lower = name.to_lowercase();
    let mut rest = lower.as_str();
    while let Some(first) = rest.chars().next() {
        if first.is_ascii_digit() {
            let end = rest.find(|c: char| !c.is_ascii_digit());
            let (digits, after) = rest.split_at(end.unwrap_or(rest.len()));
            let digits = digits.trim_start_matches('0');
            key.push(b'0');
            key.extend((digits.len() as u32).to_be_bytes());
            key.extend(digits.as_bytes());
            rest = after;
            continue;
        }
        match first {
            '/' | '\\' => key.push(1),
            _ => key.extend(first.encode_utf8(&mut [0; 4]).as_bytes()),
        }
        rest = &rest[first.len_utf8()..];
    }
    key
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_are_pictures_of_the_user() {
        for page in ["1.jpg", "Vol 1/001.PNG", "a\\b.webp"] {
            assert!(is_page(page), "{page}");
        }
        for other in [
            "__MACOSX/._1.jpg",
            "__MACOSX/1.jpg",
            "a/._1.jpg",
            "Thumbs.db",
            "ComicInfo.xml",
            "folder.jpg/",
            "clip.mp4",
        ] {
            assert!(!is_page(other), "{other}");
        }
    }

    #[test]
    fn pages_are_in_natural_order() {
        let sorted = [
            "a/2.jpg",
            "a/10.jpg",
            "a 1/1.jpg",
            "B/p1.jpg",
            "b/P02.jpg",
            "b/p3.jpg",
        ];
        let mut names = sorted;
        names.reverse();
        names.sort_by_cached_key(|name| order(name));
        assert_eq!(names, sorted);
    }
}
