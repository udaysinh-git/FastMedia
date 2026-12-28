//! The two forms in which servers list a folder.

use fm_core::{EntryFlags, MediaKind};
use fm_vfs::{Name, Stat};

use fm_core::clock;

/// An entry, and whether it is a link of which nothing else is known.
pub(super) struct Listed {
    pub name: Vec<u8>,
    pub stat: Stat,
    pub is_link: bool,
}

fn stat(name: &[u8], is_folder: bool, size: Option<u64>, seconds: Option<i64>) -> Stat {
    let mut flags = EntryFlags::empty();
    flags.set(EntryFlags::HIDDEN, name.starts_with(b"."));
    Stat {
        kind: if is_folder {
            MediaKind::Folder
        } else {
            MediaKind::from_name(&String::from_utf8_lossy(name))
        },
        size: size.filter(|_| !is_folder),
        mtime_ns: seconds.and_then(|seconds| seconds.checked_mul(1_000_000_000)),
        flags,
    }
}

/// `20250102030405`, with or without parts of a second.
pub(super) fn date(text: &str) -> Option<i64> {
    let digits = text.get(..14)?;
    let part = |from: usize, len: usize| digits.get(from..from + len)?.parse::<i64>().ok();
    let year = part(0, 4)?;
    Some(clock::seconds([
        year,
        part(4, 2)?,
        part(6, 2)?,
        part(8, 2)?,
        part(10, 2)?,
        part(12, 2)?,
    ]))
}

/// `type=file;size=12;modify=20250102030405; name`, which a program was meant to read.
pub(super) fn facts(line: &[u8]) -> Option<Listed> {
    let at = line.iter().position(|byte| *byte == b' ')?;
    let (facts, name) = (std::str::from_utf8(&line[..at]).ok()?, &line[at + 1..]);
    let fact = |wanted: &str| {
        let mut all = facts.split(';').filter_map(|fact| fact.split_once('='));
        all.find(|(name, _)| name.eq_ignore_ascii_case(wanted))
            .map(|(_, value)| value)
    };
    let kind = fact("type")?.to_ascii_lowercase();
    let size = fact("size").and_then(|size| size.parse().ok());
    let is_link = kind.starts_with("os.unix=s");
    // `cdir` and `pdir` are the folder itself and the one above it.
    if !matches!(&*kind, "file" | "dir") && !is_link {
        return None;
    }
    // Some send the whole path.
    let name = name.rsplit(|byte| *byte == b'/').next().unwrap_or(name);
    Some(Listed {
        name: name.to_vec(),
        stat: stat(name, kind == "dir", size, fact("modify").and_then(date)),
        is_link,
    })
}

/// A line that was meant for people, as `ls -l` or the server of Windows writes it. `now` in
/// seconds since 1970 is for dates without a year.
pub(super) fn line(line: &[u8], now: i64) -> Option<Listed> {
    match line.first()? {
        b'-' | b'd' | b'l' => unix(line, now),
        byte if byte.is_ascii_digit() => windows(line),
        _ => None,
    }
}

/// The next word, and the rest after it with its spaces.
fn word(line: &[u8]) -> Option<(&str, &[u8])> {
    let start = line.iter().position(|byte| *byte != b' ')?;
    let line = &line[start..];
    let end = line.iter().position(|byte| *byte == b' ');
    let (word, rest) = line.split_at(end.unwrap_or(line.len()));
    Some((std::str::from_utf8(word).ok()?, rest))
}

fn unix(line: &[u8], now: i64) -> Option<Listed> {
    let (kind, is_link) = (line[0], line[0] == b'l');
    let mut rest = line;
    let mut words = Vec::with_capacity(8);
    // Rights, links, owner, group, size and date. Some leave the group out.
    let month = loop {
        let (next, after) = word(rest)?;
        if words.len() >= 3 && clock::month(next).is_some() {
            rest = after;
            break clock::month(next)?;
        }
        if words.len() > 8 {
            return None;
        }
        words.push(next);
        rest = after;
    };
    let size = words.last()?.parse().ok();
    let (day, after) = word(rest)?;
    let (year, after) = word(after)?;
    let day = day.parse().ok()?;
    let seconds = match year.split_once(':') {
        Some((hour, minute)) => {
            let clock = [day, hour.parse().ok()?, minute.parse().ok()?];
            let of = |year| clock::seconds([year, month, clock[0], clock[1], clock[2], 0]);
            let year = clock::parts(now)[0];
            // A day ahead can be another time zone. More than that was in the last year.
            if of(year) > now + 86_400 {
                of(year - 1)
            } else {
                of(year)
            }
        }
        None => clock::seconds([year.parse().ok()?, month, day, 0, 0, 0]),
    };
    // Exactly one space, because a name can begin with one.
    let mut name = after.strip_prefix(b" ")?;
    if is_link && let Some(at) = name.windows(4).position(|part| part == b" -> ") {
        name = &name[..at];
    }
    if name.is_empty() || matches!(name, b"." | b"..") {
        return None;
    }
    Some(Listed {
        name: name.to_vec(),
        stat: stat(name, kind == b'd', size, Some(seconds)),
        is_link,
    })
}

/// `01-31-25  03:04PM       <DIR>          name`
fn windows(line: &[u8]) -> Option<Listed> {
    let (day, rest) = word(line)?;
    let (time, rest) = word(rest)?;
    let (size, rest) = word(rest)?;
    let start = rest.iter().position(|byte| *byte != b' ')?;
    let name = &rest[start..];
    let day: Vec<i64> = day
        .split('-')
        .filter_map(|part| part.parse().ok())
        .collect();
    let [month, day, year] = day[..] else {
        return None;
    };
    let year = match year {
        0..70 => year + 2_000,
        70..100 => year + 1_900,
        _ => year,
    };
    let (hour, rest) = time.split_once(':')?;
    let minute = rest.get(..2)?.parse().ok()?;
    let hour: i64 = hour.parse().ok()?;
    let hour = match rest.get(2..) {
        Some("PM") => hour % 12 + 12,
        Some("AM") => hour % 12,
        _ => hour,
    };
    let seconds = clock::seconds([year, month, day, hour, minute, 0]);
    let is_folder = size == "<DIR>";
    Some(Listed {
        name: name.to_vec(),
        stat: stat(name, is_folder, size.parse().ok(), Some(seconds)),
        is_link: false,
    })
}

pub(super) fn entry(listed: Listed) -> Option<fm_vfs::Entry> {
    let name = &listed.name[..];
    if matches!(name, b"" | b"." | b"..") || name.contains(&b'/') || name.contains(&0) {
        return None;
    }
    Some(fm_vfs::Entry {
        name: Name::from(name),
        stat: listed.stat,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 86_400 * 1_000_000_000;

    #[test]
    fn lines_for_programs() {
        let one = facts(b"Type=file;Size=12;Modify=20250102030405.123;UNIX.mode=0644; a b.jpg");
        let one = one.unwrap();
        assert_eq!((&*one.name, one.stat.size), (&b"a b.jpg"[..], Some(12)));
        assert_eq!(one.stat.mtime_ns, Some(1_735_787_045_000_000_000));
        let folder = facts(b"type=dir;modify=20250102030405; sub").unwrap();
        assert_eq!(folder.stat.kind, MediaKind::Folder);
        assert!(facts(b"type=cdir;modify=20250102030405; .").is_none());
    }

    #[test]
    fn lines_for_people() {
        let now = clock::seconds([2025, 3, 1, 12, 0, 0]);
        let one = |text: &str| line(text.as_bytes(), now).unwrap();
        let file = one("-rw-r--r--    1 1000     1000       123 Feb 28 09:12  two  spaces.jpg");
        assert_eq!(
            (&*file.name, file.stat.size),
            (&b" two  spaces.jpg"[..], Some(123))
        );
        let time = clock::seconds([2025, 2, 28, 9, 12, 0]) * 1_000_000_000;
        assert_eq!(file.stat.mtime_ns, Some(time));
        let old = one("-rw-r--r--    1 ftp      ftp            5 Dec 24 09:12 may 3 2020");
        let time = clock::seconds([2024, 12, 24, 9, 12, 0]) * 1_000_000_000;
        assert_eq!(
            (old.stat.mtime_ns, &*old.name),
            (Some(time), &b"may 3 2020"[..])
        );
        let folder = one("drwxr-xr-x    2 0        0            4096 Jan 02  1970 pub");
        assert_eq!(
            (folder.stat.kind, folder.stat.size),
            (MediaKind::Folder, None)
        );
        assert_eq!(folder.stat.mtime_ns, Some(DAY));
        let link = one("lrwxrwxrwx    1 0        0               7 Jan 02  1970 now -> pub/new");
        assert!(link.is_link && link.name == b"now");
        let windows = one("01-02-70  12:00AM                  512 a b.jpg");
        assert_eq!(
            (&*windows.name, windows.stat.size),
            (&b"a b.jpg"[..], Some(512))
        );
        assert_eq!(windows.stat.mtime_ns, Some(DAY));
        assert_eq!(
            one("01-02-70  12:00PM  <DIR>  sub").stat.kind,
            MediaKind::Folder
        );
        assert!(line(b"total 12", now).is_none());
    }
}
