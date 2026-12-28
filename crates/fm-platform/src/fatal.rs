/// Shows why the program ends in a dialog of the system and waits until it is closed. Does nothing
/// when somebody reads standard error, which a program with windows does not have on Windows.
#[cfg(windows)]
pub fn show_error(title: &str, text: &str) {
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        MB_ICONERROR, MB_OK, MB_SETFOREGROUND, MessageBoxW,
    };

    // SAFETY: the call takes a constant and returns a handle that nobody has to close.
    let output = unsafe { GetStdHandle(STD_ERROR_HANDLE) };
    if !output.is_null() && output != INVALID_HANDLE_VALUE {
        return;
    }
    let wide = |text: &str| -> Vec<u16> { text.encode_utf16().chain([0]).collect() };
    let (title, text) = (wide(title), wide(text));
    // SAFETY: both texts end with a zero and live until the call returns.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONERROR | MB_SETFOREGROUND,
        );
    }
}

/// Does nothing here: the error is on standard error, and there is no dialog without a window.
#[cfg(not(windows))]
pub fn show_error(_: &str, _: &str) {}
