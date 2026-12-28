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
    /// Where the work area reaches the end of the monitor.
    pub fn unreserved(monitor: &RECT, work: &RECT) -> Self {
        let sides = [
            (ABE_LEFT, monitor.left == work.left),
            (ABE_TOP, monitor.top == work.top),
            (ABE_RIGHT, monitor.right == work.right),
            (ABE_BOTTOM, monitor.bottom == work.bottom),
        ];
        let free = sides.into_iter().filter(|(_, is_free)| *is_free);
        Self(free.fold(0, |edges, (edge, _)| edges | 1 << edge))
    }

    pub fn both(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    pub fn leave_free(self, rect: &mut RECT) {
        let has = |edge: u32| self.0 & (1 << edge) != 0;
        rect.left += i32::from(has(ABE_LEFT)) * GAP;
        rect.top += i32::from(has(ABE_TOP)) * GAP;
        rect.right -= i32::from(has(ABE_RIGHT)) * GAP;
        rect.bottom -= i32::from(has(ABE_BOTTOM)) * GAP;
    }
}

/// The monitor under `rect`, and its sides where nothing reserves space. A visible taskbar does, so
/// a hidden one can only be at the others.
pub fn free_sides(rect: &RECT) -> Option<(isize, Edges)> {
    // SAFETY: a query about a rectangle that outlives the call.
    let monitor = unsafe { MonitorFromRect(rect, MONITOR_DEFAULTTONEAREST) };
    let info = monitor_info(monitor)?;
    Some((
        monitor as isize,
        Edges::unreserved(&info.rcMonitor, &info.rcWork),
    ))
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
