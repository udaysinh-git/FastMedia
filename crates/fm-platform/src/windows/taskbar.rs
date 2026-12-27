//! Taskbars that hide themselves. A maximised window has to leave them a few pixels, or the
//! pointer cannot call them back.

use std::sync::OnceLock;

use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect,
};
use windows_sys::Win32::UI::Shell::{
    ABE_BOTTOM, ABE_LEFT, ABE_RIGHT, ABE_TOP, ABM_GETAUTOHIDEBAREX, APPBARDATA, SHAppBarMessage,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, RegisterWindowMessageW};
use windows_sys::w;

/// Width of the free edge in physical pixels.
const GAP: i32 = 2;

/// The sides of a monitor with a hidden taskbar, one bit for each `ABE_` value.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Edges(pub usize);

impl Edges {
    pub fn leave_free(self, rect: &mut RECT) {
        let has = |edge: u32| self.0 & (1 << edge) != 0;
        rect.left += i32::from(has(ABE_LEFT)) * GAP;
        rect.top += i32::from(has(ABE_TOP)) * GAP;
        rect.right -= i32::from(has(ABE_RIGHT)) * GAP;
        rect.bottom -= i32::from(has(ABE_BOTTOM)) * GAP;
    }
}

/// The monitor under `rect`, when nothing on it reserves space. A visible taskbar does, so only
/// such a monitor can have a hidden one.
pub fn unreserved_monitor(rect: &RECT) -> Option<isize> {
    // SAFETY: a query about a rectangle that outlives the call.
    let monitor = unsafe { MonitorFromRect(rect, MONITOR_DEFAULTTONEAREST) };
    let info = monitor_info(monitor)?;
    let sides = |rect: RECT| [rect.left, rect.top, rect.right, rect.bottom];
    (sides(info.rcWork) == sides(info.rcMonitor)).then_some(monitor as isize)
}

pub fn monitor_info(monitor: HMONITOR) -> Option<MONITORINFO> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `info` has its size set and outlives the call. A dead monitor gives 0.
    (unsafe { GetMonitorInfoW(monitor, &mut info) } != 0).then_some(info)
}

/// Asks the shell for the hidden taskbars of a monitor. It may be slow to answer, so a thread
/// waits for it and posts [`answer`] to the window: the edges, then the monitor.
pub fn ask(hwnd: HWND, monitor: isize) {
    let hwnd = hwnd as isize;
    let asked = std::thread::Builder::new()
        .name("taskbar".into())
        .spawn(move || {
            let Some(info) = monitor_info(monitor as HMONITOR) else {
                return;
            };
            let mut edges = 0;
            for edge in [ABE_LEFT, ABE_TOP, ABE_RIGHT, ABE_BOTTOM] {
                let mut data = APPBARDATA {
                    cbSize: size_of::<APPBARDATA>() as u32,
                    uEdge: edge,
                    rc: info.rcMonitor,
                    ..Default::default()
                };
                // SAFETY: `data` has its size set and outlives the call.
                if unsafe { SHAppBarMessage(ABM_GETAUTOHIDEBAREX, &mut data) } != 0 {
                    edges |= 1 << edge;
                }
            }
            // SAFETY: the message holds numbers only. A window that is gone gives an error.
            unsafe { PostMessageW(hwnd as HWND, answer(), edges, monitor) };
        });
    if let Err(error) = asked {
        tracing::debug!(%error, "cannot look for a hidden taskbar");
    }
}

/// The message that [`ask`] posts.
pub fn answer() -> u32 {
    static MESSAGE: OnceLock<u32> = OnceLock::new();
    // SAFETY: the name is a static string that ends with a zero.
    *MESSAGE.get_or_init(|| unsafe { RegisterWindowMessageW(w!("FastMediaHiddenTaskbar")) })
}
