use raw_window_handle::HasWindowHandle;

/// Fills a window with one colour while there is no GPU surface to draw with. On Windows a window
/// that is still hidden gets the colour in the moment in which it appears.
///
/// Call it on the thread of the event loop. Does nothing on Linux: Wayland shows no window before
/// its first buffer, and X11 keeps its own background.
pub fn paint_canvas(window: &impl HasWindowHandle, rgb: [u8; 3]) {
    if let Ok(handle) = window.window_handle() {
        system::paint(handle.as_raw(), rgb);
    }
}

#[cfg(windows)]
pub(crate) use system::erase;

#[cfg(windows)]
mod system {
    use raw_window_handle::RawWindowHandle;
    use windows_sys::Win32::Foundation::{HWND, RECT};
    use windows_sys::Win32::Graphics::Gdi::{
        CreateSolidBrush, DeleteObject, FillRect, GetDC, HDC, ReleaseDC,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetClientRect, IsWindowVisible, RemovePropW, SetPropW,
    };
    use windows_sys::core::w;

    /// Set, so that a colour of zeros is a value too.
    const KNOWN: u32 = 1 << 24;

    pub fn paint(handle: RawWindowHandle, [r, g, b]: [u8; 3]) {
        let RawWindowHandle::Win32(handle) = handle else {
            return;
        };
        let hwnd = handle.hwnd.get() as HWND;
        let color = u32::from_le_bytes([r, g, b, 0]);
        // SAFETY: the caller's borrowed handle keeps the window alive for the whole call. The
        // property is a number.
        unsafe {
            if IsWindowVisible(hwnd) == 0 {
                // Windows keeps nothing that is painted while hidden.
                SetPropW(hwnd, w!("FastMediaCanvas"), (color | KNOWN) as usize as _);
                return;
            }
            RemovePropW(hwnd, w!("FastMediaCanvas"));
            let dc = GetDC(hwnd);
            if !dc.is_null() {
                fill(hwnd, dc, color);
                ReleaseDC(hwnd, dc);
            }
        }
    }

    /// For the first `WM_ERASEBKGND` of a window, which comes while it appears. Returns false when
    /// there is no colour for it.
    pub fn erase(hwnd: HWND, dc: HDC) -> bool {
        // SAFETY: a property that is not there gives null, and so does a dead window.
        let color = unsafe { RemovePropW(hwnd, w!("FastMediaCanvas")) } as usize as u32;
        if color & KNOWN == 0 {
            return false;
        }
        fill(hwnd, dc, color & !KNOWN);
        true
    }

    fn fill(hwnd: HWND, dc: HDC, color: u32) {
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        // SAFETY: the callers hold the device context. The brush is created and deleted here, and
        // `rect` outlives the calls.
        unsafe {
            let brush = CreateSolidBrush(color);
            if !brush.is_null() {
                if GetClientRect(hwnd, &mut rect) != 0 {
                    FillRect(dc, &rect, brush);
                }
                DeleteObject(brush);
            }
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
