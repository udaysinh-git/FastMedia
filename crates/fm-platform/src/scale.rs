/// The likely scale factor of the first window, for work that starts before the window exists.
#[cfg(windows)]
pub fn expected_scale() -> f64 {
    use windows_sys::Win32::UI::HiDpi::GetDpiForSystem;

    const DEFAULT_DPI: f64 = 96.0;
    // SAFETY: a query without arguments. The manifest makes the program aware of the real DPI.
    f64::from(unsafe { GetDpiForSystem() }) / DEFAULT_DPI
}

/// The likely scale factor of the first window, for work that starts before the window exists.
#[cfg(not(windows))]
pub fn expected_scale() -> f64 {
    // Nearly every Mac has a Retina display. Linux tells the scale only to its windows.
    if cfg!(target_os = "macos") { 2.0 } else { 1.0 }
}
