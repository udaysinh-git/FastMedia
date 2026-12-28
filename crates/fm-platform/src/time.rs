/// Year, month, day, hour, minute and second on the clock of the user. `seconds` count from the
/// start of 1970 in UTC.
#[cfg(windows)]
pub fn local_time(seconds: i64) -> Option<[u32; 6]> {
    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    // Windows counts steps of 100 ns from the start of 1601.
    let steps = seconds
        .checked_add(11_644_473_600)?
        .checked_mul(10_000_000)?;
    let steps = u64::try_from(steps).ok()?;
    let time = FILETIME {
        dwLowDateTime: steps as u32,
        dwHighDateTime: (steps >> 32) as u32,
    };
    let (mut there, mut here) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    // SAFETY: all pointers lead to values on the stack, and no time zone means that of the user.
    let is_known = unsafe {
        FileTimeToSystemTime(&raw const time, &raw mut there) != 0
            && SystemTimeToTzSpecificLocalTime(std::ptr::null(), &raw const there, &raw mut here)
                != 0
    };
    let parts = [
        here.wYear,
        here.wMonth,
        here.wDay,
        here.wHour,
        here.wMinute,
        here.wSecond,
    ];
    is_known.then(|| parts.map(u32::from))
}

/// Year, month, day, hour, minute and second on the clock of the user. `seconds` count from the
/// start of 1970 in UTC.
#[cfg(not(windows))]
pub fn local_time(seconds: i64) -> Option<[u32; 6]> {
    use std::ffi::{c_int, c_long};

    /// `struct tm`, which glibc, musl and macOS lay out in the same way.
    #[repr(C)]
    struct Parts {
        second: c_int,
        minute: c_int,
        hour: c_int,
        day: c_int,
        month: c_int,
        year: c_int,
        week_day: c_int,
        year_day: c_int,
        is_summer: c_int,
        offset: c_long,
        zone: *const std::ffi::c_char,
    }
    unsafe extern "C" {
        fn localtime_r(time: *const i64, parts: *mut Parts) -> *mut Parts;
    }
    let mut parts = std::mem::MaybeUninit::<Parts>::zeroed();
    // SAFETY: `time_t` has 64 bits on every system that we build for, and the function writes
    // nothing but one `struct tm`. Zeros are valid for each field, so it is read in any case.
    let parts = unsafe {
        let found = localtime_r(&raw const seconds, parts.as_mut_ptr());
        (!found.is_null()).then(|| parts.assume_init())
    }?;
    let part = |value: c_int| u32::try_from(value).ok();
    Some([
        part(parts.year + 1900)?,
        part(parts.month + 1)?,
        part(parts.day)?,
        part(parts.hour)?,
        part(parts.minute)?,
        part(parts.second)?,
    ])
}

/// Day and time as the user has set them in the system. `None` where the system has no such setting.
#[cfg(windows)]
pub fn date_text([year, month, day, hour, minute, _]: [u32; 6]) -> Option<String> {
    use windows_sys::Win32::Foundation::SYSTEMTIME;
    use windows_sys::Win32::Globalization::{
        DATE_SHORTDATE, GetDateFormatEx, GetTimeFormatEx, TIME_NOSECONDS,
    };
    let part = |value: u32| u16::try_from(value).ok();
    let time = SYSTEMTIME {
        wYear: part(year)?,
        wMonth: part(month)?,
        wDay: part(day)?,
        wHour: part(hour)?,
        wMinute: part(minute)?,
        ..Default::default()
    };
    let none = std::ptr::null();
    let (mut date, mut clock) = ([0_u16; 80], [0_u16; 80]);
    // SAFETY: the buffers are as long as said, and no name means the format of the user.
    let lengths = unsafe {
        [
            GetDateFormatEx(
                none,
                DATE_SHORTDATE,
                &raw const time,
                none,
                date.as_mut_ptr(),
                date.len() as i32,
                none,
            ),
            GetTimeFormatEx(
                none,
                TIME_NOSECONDS,
                &raw const time,
                none,
                clock.as_mut_ptr(),
                clock.len() as i32,
            ),
        ]
    };
    // Each length counts the zero at the end, and is 0 after a failure.
    let text = |buffer: &[u16], length: i32| {
        let length = usize::try_from(length).ok()?.checked_sub(1)?;
        Some(String::from_utf16_lossy(buffer.get(..length)?))
    };
    Some(format!(
        "{} {}",
        text(&date, lengths[0])?,
        text(&clock, lengths[1])?
    ))
}

/// Day and time as the user has set them in the system. `None` where the system has no such setting.
#[cfg(not(windows))]
pub fn date_text(_: [u32; 6]) -> Option<String> {
    None
}

/// What the user has chosen in the system between the whole and the broken part of a number. `None`
/// where the system has no such setting.
#[cfg(windows)]
pub fn decimal_mark() -> Option<String> {
    use windows_sys::Win32::Globalization::{GetLocaleInfoEx, LOCALE_SDECIMAL};
    // At most three characters and the zero at the end.
    let mut mark = [0_u16; 4];
    // SAFETY: the buffer is as long as said, and no name means the format of the user.
    let length = unsafe {
        GetLocaleInfoEx(
            std::ptr::null(),
            LOCALE_SDECIMAL,
            mark.as_mut_ptr(),
            mark.len() as i32,
        )
    };
    // The length counts the zero, and is 0 after a failure.
    let length = usize::try_from(length).ok()?.checked_sub(1)?;
    let mark = String::from_utf16(mark.get(..length)?).ok()?;
    (!mark.is_empty()).then_some(mark)
}

/// What the user has chosen in the system between the whole and the broken part of a number. `None`
/// where the system has no such setting.
#[cfg(not(windows))]
pub fn decimal_mark() -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    #[test]
    fn windows_has_a_decimal_mark() {
        assert_eq!(super::decimal_mark().is_some(), cfg!(windows));
    }
}
