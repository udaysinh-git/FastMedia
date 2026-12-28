//! What the user has chosen for all programs. Cheap enough to ask each time.

/// Whether the system asks programs not to move things. Windows says so; elsewhere it is no.
#[cfg(windows)]
pub fn reduces_motion() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW,
    };
    let mut animates = 1_i32;
    // SAFETY: this query writes one BOOL.
    let known = unsafe {
        SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut animates).cast(), 0)
    };
    known != 0 && animates == 0
}

/// Whether the system asks programs not to move things. Windows says so; elsewhere it is no.
#[cfg(not(windows))]
pub fn reduces_motion() -> bool {
    false
}

/// Whether the contrast theme of Windows is on.
#[cfg(windows)]
pub fn high_contrast() -> bool {
    use windows_sys::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
    use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETHIGHCONTRAST, SystemParametersInfoW};
    let mut contrast = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    // SAFETY: the structure is writable and says its own size.
    let known = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            contrast.cbSize,
            (&raw mut contrast).cast(),
            0,
        )
    };
    known != 0 && contrast.dwFlags & HCF_HIGHCONTRASTON != 0
}

/// Whether the contrast theme of Windows is on.
#[cfg(not(windows))]
pub fn high_contrast() -> bool {
    false
}

/// The longest time between the two clicks of a double click, where the system has one.
#[cfg(windows)]
pub fn double_click_time() -> Option<std::time::Duration> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
    // SAFETY: a query without arguments.
    let time = unsafe { GetDoubleClickTime() };
    Some(std::time::Duration::from_millis(time.into()))
}

/// The longest time between the two clicks of a double click, where the system has one.
#[cfg(not(windows))]
pub fn double_click_time() -> Option<std::time::Duration> {
    None
}
