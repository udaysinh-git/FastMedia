use raw_window_handle::HasWindowHandle;

/// Fills a visible window with one colour while there is no GPU surface to draw with.
///
/// Call it on the thread of the event loop. Does nothing on Linux: Wayland shows no window before
/// its first buffer, and X11 keeps its own background.
pub fn paint_canvas(window: &impl HasWindowHandle, rgb: [u8; 3]) {
    if let Ok(handle) = window.window_handle() {
        system::paint(handle.as_raw(), rgb);
    }
}

#[cfg(windows)]
mod system {
    use raw_window_handle::RawWindowHandle;
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::Graphics::Gdi::{
        CreateSolidBrush, DeleteObject, FillRect, GetDC, ReleaseDC,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect;

    pub fn paint(handle: RawWindowHandle, [r, g, b]: [u8; 3]) {
        let RawWindowHandle::Win32(handle) = handle else {
            return;
        };
        let hwnd = handle.hwnd.get() as _;
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        // SAFETY: the caller's borrowed handle keeps the window alive for the whole call. The
        // device context and the brush are created and released here.
        unsafe {
            let dc = GetDC(hwnd);
            if dc.is_null() {
                return;
            }
            let brush = CreateSolidBrush(u32::from_le_bytes([r, g, b, 0]));
            if !brush.is_null() {
                if GetClientRect(hwnd, &mut rect) != 0 {
                    FillRect(dc, &rect, brush);
                }
                DeleteObject(brush);
            }
            ReleaseDC(hwnd, dc);
        }
    }
}

#[cfg(target_os = "macos")]
mod system {
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    use raw_window_handle::RawWindowHandle;

    pub fn paint(handle: RawWindowHandle, rgb: [u8; 3]) {
        let RawWindowHandle::AppKit(handle) = handle else {
            return;
        };
        let [r, g, b] = rgb.map(|v| f64::from(v) / 255.0);
        // SAFETY: the handle names a live NSView on the main thread. The selectors exist since
        // macOS 10.7 and take the argument types given here, with CGFloat being f64.
        unsafe {
            let view: &AnyObject = handle.ns_view.cast().as_ref();
            let window: Option<Retained<AnyObject>> = msg_send![view, window];
            let Some(window) = window else { return };
            let color: Retained<AnyObject> = msg_send![
                class!(NSColor),
                colorWithSRGBRed: r,
                green: g,
                blue: b,
                alpha: 1.0f64,
            ];
            let () = msg_send![&*window, setBackgroundColor: &*color];
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod system {
    use raw_window_handle::RawWindowHandle;

    pub fn paint(_: RawWindowHandle, _: [u8; 3]) {}
}
