//! Dates in the forms that servers use, without a calendar library. All of them are in UTC.

/// Seconds since 1970 of a year, month, day, hour, minute and second.
pub(crate) fn seconds([year, month, day, hour, minute, second]: [i64; 6]) -> i64 {
    // The days of a year that begins in March, so that the leap day is the last one.
    let (year, month) = if month > 2 {
        (year, month - 3)
    } else {
        (year - 1, month + 9)
    };
    let days = 365 * year + year.div_euclid(4) - year.div_euclid(100)
        + year.div_euclid(400)
        + (153 * month + 2) / 5
        + day
        - 719_469;
    ((days * 24 + hour) * 60 + minute) * 60 + second
}

/// The other way around.
pub(crate) fn parts(seconds: i64) -> [i64; 6] {
    let (days, time) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day = shifted.rem_euclid(146_097);
    let year = (day - day / 1_460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let day = day - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    let year = year + era * 400 + i64::from(month <= 2);
    [year, month, day, time / 3_600, time / 60 % 60, time % 60]
}

/// The number of a month by its first three letters.
pub(crate) fn month(name: &str) -> Option<i64> {
    const MONTHS: &str = "JanFebMarAprMayJunJulAugSepOctNovDec";
    let name = Some(name).filter(|name| name.len() == 3)?;
    Some(MONTHS.find(name).filter(|at| at % 3 == 0)? as i64 / 3 + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_go_both_ways() {
        for (date, wanted) in [
            ([1970, 1, 1, 0, 0, 0], 0),
            ([2013, 5, 24, 0, 0, 0], 1_369_353_600),
            ([2000, 2, 29, 23, 59, 59], 951_868_799),
            ([1994, 11, 6, 8, 49, 37], 784_111_777),
        ] {
            assert_eq!(seconds(date), wanted);
            assert_eq!(parts(wanted), date);
        }
        assert_eq!((month("Dec"), month("anF")), (Some(12), None));
    }
}
