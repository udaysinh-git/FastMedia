use std::sync::OnceLock;
use std::time::Duration;

use crate::t;

static DECIMAL_MARK: OnceLock<String> = OnceLock::new();

/// The one that the user has chosen in the system. Without this call the translation has its own,
/// as for a mark that a number field could not read again.
pub fn set_decimal_mark(mark: String) {
    if matches!(&*mark, "." | ",") {
        let _ = DECIMAL_MARK.set(mark);
    }
}

pub(crate) fn decimal_mark() -> String {
    let mark = DECIMAL_MARK.get().cloned();
    mark.unwrap_or_else(|| t!("kit-decimal-mark"))
}

/// `11.8 MB`, with one decimal from a kilobyte on. A kilobyte has 1000 bytes.
pub fn file_size(bytes: u64) -> String {
    with_mark(bytes, &decimal_mark())
}

fn with_mark(bytes: u64, mark: &str) -> String {
    if bytes < 1000 {
        return t!("kit-size-bytes", count = bytes);
    }
    // Tenths of a unit in whole numbers, so that no rounding shows "1000.0 kB".
    let mut unit = 1000;
    let mut step = 0;
    let mut tenths = rounded_tenths(bytes, unit);
    while tenths >= 10_000 && step < 3 {
        unit *= 1000;
        step += 1;
        tenths = rounded_tenths(bytes, unit);
    }
    let size = format!("{}{mark}{}", tenths / 10, tenths % 10);
    match step {
        0 => t!("kit-size-kb", size = size),
        1 => t!("kit-size-mb", size = size),
        2 => t!("kit-size-gb", size = size),
        _ => t!("kit-size-tb", size = size),
    }
}

fn rounded_tenths(bytes: u64, unit: u64) -> u64 {
    let (bytes, unit) = (u128::from(bytes), u128::from(unit));
    ((bytes * 10 + unit / 2) / unit) as u64
}

/// `m:ss`, or `h:mm:ss` from an hour on.
pub fn duration(time: Duration) -> String {
    let seconds = time.as_secs();
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// `6000 x 4000`
pub fn dimensions(width: u32, height: u32) -> String {
    t!(
        "kit-dimensions",
        width = width.to_string(),
        height = height.to_string()
    )
}

/// The frame counter, `37 / 412`, the same in every place. A total that still grows has a `+`.
pub fn counter(position: usize, total: usize, complete: bool) -> String {
    let (position, total) = (position.to_string(), total.to_string());
    if complete {
        t!("kit-counter", position = position, total = total)
    } else {
        t!("kit-counter-listing", position = position, total = total)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_have_one_decimal() {
        let sizes = [
            (0, "0 bytes"),
            (1, "1 byte"),
            (999, "999 bytes"),
            (1000, "1.0 kB"),
            (11_800_000, "11.8 MB"),
            (999_949, "999.9 kB"),
            (999_950, "1.0 MB"),
            (2_100_000_000, "2.1 GB"),
            (u64::MAX, "18446744.1 TB"),
        ];
        for (bytes, text) in sizes {
            assert_eq!(file_size(bytes), text);
        }
    }

    #[test]
    fn sizes_take_the_mark_of_the_system() {
        assert_eq!(with_mark(11_800_000, ","), "11,8 MB");
    }

    #[test]
    fn times_and_counters() {
        assert_eq!(duration(Duration::from_millis(42_900)), "0:42");
        assert_eq!(duration(Duration::from_secs(724)), "12:04");
        assert_eq!(duration(Duration::from_secs(6130)), "1:42:10");
        assert_eq!(dimensions(6000, 4000), "6000 x 4000");
        assert_eq!(counter(37, 1412, true), "37 / 1412");
        assert_eq!(counter(37, 412, false), "37 / 412+");
    }
}
