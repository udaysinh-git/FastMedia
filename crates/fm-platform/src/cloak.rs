use raw_window_handle::HasWindowHandle;

/// Keeps a window off the screen although it is visible for the system, or brings it back. That
/// takes no time, while the first `ShowWindow` of a process loads the libraries for text input and
/// takes 40 to 100 ms. Returns whether it worked, which it does on Windows only.
pub fn cloak(window: &impl HasWindowHandle, on: bool) -> bool {
    let Ok(handle) = window.window_handle() else {
        return false;
    };
    system::cloak(handle.as_raw(), on)
}

#[cfg(windows)]
mod system {
    use raw_window_handle::RawWindowHandle;
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAK, DwmSetWindowAttribute};

    pub fn cloak(handle: RawWindowHandle, on: bool) -> bool {
        let RawWindowHandle::Win32(handle) = handle else {
            return false;
        };
        let hwnd = handle.hwnd.get() as HWND;
        let value = i32::from(on);
        // SAFETY: the borrowed handle keeps the window alive, and the attribute is a BOOL of four
        // bytes.
        let result = unsafe {
            DwmSetWindowAttribute(hwnd, DWMWA_CLOAK as u32, (&raw const value).cast(), 4)
        };
        result >= 0
    }
}

#[cfg(not(windows))]
mod system {
    use raw_window_handle::RawWindowHandle;

    pub fn cloak(_: RawWindowHandle, _: bool) -> bool {
        false
    }
}
