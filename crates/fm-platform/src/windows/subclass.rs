//! The procedure in front of the one of winit.
//!
//! winit passes on what it does not know to `DefWindowProcW`, and leaves the hit test, the window
//! menu and touches outside of the client area to it. A subclass therefore needs no change in
//! winit. In three places winit adds the height of the caption that is not there any more: when
//! the program asks for an inner size, for the minimum size, and after a change of the scale.
//! These are corrected here.

use std::cell::{Cell, RefCell};
use std::ptr::null_mut;
use std::rc::Rc;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{HDC, ScreenToClient};
use windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;
use windows_sys::Win32::UI::HiDpi::{
    AdjustWindowRectExForDpi, GetDpiForWindow, GetSystemMetricsForDpi,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT, TrackMouseEvent,
};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnableMenuItem, GWL_EXSTYLE, GWL_STYLE, GetClientRect, GetCursorPos, GetSystemMenu,
    GetWindowLongW, GetWindowRect, HTCAPTION, IsIconic, IsZoomed, MF_BYCOMMAND, MF_ENABLED,
    MF_GRAYED, MINMAXINFO, PostMessageW, SC_CLOSE, SC_MAXIMIZE, SC_MINIMIZE, SC_MOVE, SC_RESTORE,
    SC_SIZE, SM_CXPADDEDBORDER, SM_CYSIZEFRAME, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOREPOSITION, SWP_NOSIZE, SWP_NOZORDER, SetForegroundWindow, SetMenuDefaultItem,
    SetWindowPos, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, WINDOWPOS, WM_DEVICECHANGE,
    WM_DISPLAYCHANGE, WM_DPICHANGED, WM_ERASEBKGND, WM_GETMINMAXINFO, WM_MOUSEMOVE, WM_NCCALCSIZE,
    WM_NCDESTROY, WM_NCHITTEST, WM_NCLBUTTONDBLCLK, WM_NCLBUTTONDOWN, WM_NCLBUTTONUP,
    WM_NCMOUSELEAVE, WM_NCMOUSEMOVE, WM_NCRBUTTONDOWN, WM_NCRBUTTONUP, WM_SETTINGCHANGE,
    WM_SYSCOMMAND, WM_WINDOWPOSCHANGING, WS_THICKFRAME, WindowFromPoint,
};
use winit::window::WindowId;

use super::hit::{self, Client, Shape};
use super::taskbar::{self, Edges};
use crate::{EventSink, FrameError, PlatformEvent, StripButton, StripLayout, canvas};

/// Tells this subclass from others with the same procedure. There is one per window.
const ID: usize = 1;
const DEFAULT_DPI: f32 = 96.0;
/// Of `WM_DEVICECHANGE`. Windows tells every window about disks without being asked.
const DBT_DEVICEARRIVAL: u32 = 0x8000;
const DBT_DEVICEREMOVECOMPLETE: u32 = 0x8004;

/// Calls into the system and into `sink` may come back to the procedure, so nothing here stays
/// borrowed during one.
pub struct State {
    window: WindowId,
    sink: EventSink,
    /// None until the first layout.
    strip: RefCell<Option<StripLayout>>,
    hover: Cell<Option<StripButton>>,
    pressed: Cell<Option<StripButton>>,
    /// Where the pointer is on the strip itself, in the client area.
    pointer: Cell<Option<[i32; 2]>>,
    /// winit handles a change of the scale at the moment.
    scaling: Cell<bool>,
    /// The monitor that was last asked about, and the answer when it is there.
    taskbar: Cell<Option<(isize, Option<Edges>)>>,
    /// The window holds one count of the `Rc`.
    attached: Cell<bool>,
}

impl State {
    pub fn attach(hwnd: HWND, window: WindowId, sink: EventSink) -> Result<Rc<Self>, FrameError> {
        let state = Rc::new(Self {
            window,
            sink,
            strip: RefCell::default(),
            hover: Cell::default(),
            pressed: Cell::default(),
            pointer: Cell::default(),
            scaling: Cell::default(),
            taskbar: Cell::default(),
            attached: Cell::new(true),
        });
        let data = Rc::into_raw(state.clone());
        // SAFETY: `data` stays valid until `detach` removes the subclass.
        if unsafe { SetWindowSubclass(hwnd, Some(procedure), ID, data as usize) } == 0 {
            // SAFETY: gives back the count that the window did not take.
            unsafe { Rc::decrement_strong_count(data) };
            return Err(FrameError("SetWindowSubclass failed".into()));
        }
        drop_caption(hwnd);
        Ok(state)
    }

    pub fn detach(self: &Rc<Self>, hwnd: HWND) {
        if self.attached.replace(false) {
            // SAFETY: the same procedure and ID as in `attach`. The caller holds a count of its
            // own, so the state outlives this call.
            unsafe {
                RemoveWindowSubclass(hwnd, Some(procedure), ID);
                Rc::decrement_strong_count(Rc::as_ptr(self));
            }
        }
    }

    pub fn set_strip(&self, layout: &StripLayout) {
        let mut strip = self.strip.borrow_mut();
        if strip.as_ref() != Some(layout) {
            *strip = Some(layout.clone());
        }
    }

    fn hit_test(&self, hwnd: HWND, mut point: POINT) -> u32 {
        let mut rect = RECT::default();
        // SAFETY: both structures outlive the calls.
        unsafe {
            ScreenToClient(hwnd, &mut point);
            GetClientRect(hwnd, &mut rect);
        }
        let client = Client {
            width: rect.right,
            height: rect.bottom,
            scale: dpi(hwnd) as f32 / DEFAULT_DPI,
            shape: if !has_frame(hwnd) {
                Shape::FullScreen
            } else if is_maximized(hwnd) {
                Shape::Maximized
            } else {
                Shape::Normal
            },
        };
        match &*self.strip.borrow() {
            Some(strip) => client.zone(point.x, point.y, strip),
            None => client.zone(point.x, point.y, &client.first_strip()),
        }
    }

    /// Moves the upper edge of the client area to the upper edge of the window, or of the work
    /// area when maximised. `rect` holds the window before, and the result of Windows after.
    fn give_caption_to_client(&self, hwnd: HWND, window: RECT, client: &mut RECT) {
        client.top = window.top;
        if is_maximized(hwnd) {
            // The borders of a maximised window lie outside of the monitor.
            client.top += border(dpi(hwnd));
            self.hidden_taskbar(hwnd, client).leave_free(client);
        }
    }

    fn hidden_taskbar(&self, hwnd: HWND, client: &RECT) -> Edges {
        let Some((monitor, free)) = taskbar::free_sides(client) else {
            return Edges::default();
        };
        match self.taskbar.get() {
            Some((known, edges)) if known == monitor => edges.unwrap_or_default().both(free),
            _ => {
                self.taskbar.set(Some((monitor, None)));
                taskbar::ask(hwnd, monitor);
                Edges::default()
            }
        }
    }

    fn taskbar_answered(&self, hwnd: HWND, edges: Edges, monitor: isize) {
        if self.taskbar.get() == Some((monitor, None)) {
            self.taskbar.set(Some((monitor, Some(edges))));
            if edges != Edges::default() {
                update_frame(hwnd, None);
            }
        }
    }

    /// Also forgets the button that is held down, when the pointer is on another one now.
    fn set_hover(&self, hwnd: HWND, button: Option<StripButton>) {
        if self.pressed.get() != button {
            self.pressed.set(None);
        }
        let before = self.hover.replace(button);
        if before == button {
            return;
        }
        if before.is_none() {
            track_leave(hwnd);
        }
        (self.sink)(PlatformEvent::StripHover(self.window, button));
    }

    /// The pointer is on the strip, where winit believes that it has left the window.
    fn set_pointer(&self, hwnd: HWND, mut point: POINT) {
        // SAFETY: `point` outlives the call.
        unsafe { ScreenToClient(hwnd, &mut point) };
        let at = [point.x, point.y];
        let before = self.pointer.replace(Some(at));
        if before.is_none() {
            track_leave(hwnd);
        }
        if before != Some(at) {
            let at = at.map(|side| side as f32);
            (self.sink)(PlatformEvent::StripPointer(self.window, Some(at)));
        }
    }

    /// The pointer has gone from the client area to the strip, or from the strip to another place.
    fn pointer_left(&self, hwnd: HWND, from_strip: bool) {
        let mut point = POINT::default();
        // SAFETY: `point` outlives the call. The other one takes numbers.
        let is_inside = unsafe { GetCursorPos(&mut point) != 0 && WindowFromPoint(point) == hwnd };
        if from_strip {
            // Inside of the window winit tells the next place.
            if self.pointer.take().is_some() && !is_inside {
                (self.sink)(PlatformEvent::StripPointer(self.window, None));
            }
        } else if is_inside && self.hit_test(hwnd, point) == HTCAPTION {
            // The message of winit about it may have come after ours about the strip.
            self.pointer.set(None);
            self.set_pointer(hwnd, point);
        }
    }

    /// Mouse messages outside of the client area. Without an answer they go on to Windows, which
    /// moves and resizes the window. It must not see the buttons, since it would draw its own.
    fn mouse(&self, hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        let button = hit::button(wparam);
        let caption = wparam == HTCAPTION as usize;
        match msg {
            WM_NCMOUSEMOVE => {
                self.set_hover(hwnd, button);
                if caption {
                    self.set_pointer(hwnd, screen_point(lparam));
                }
            }
            WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK => self.pressed.set(button),
            WM_NCLBUTTONUP => {
                let pressed = self.pressed.take();
                if let Some(button) = button.filter(|_| pressed == button) {
                    (self.sink)(PlatformEvent::StripClick(self.window, button));
                }
            }
            WM_NCRBUTTONDOWN if caption => return Some(0),
            WM_NCRBUTTONUP if caption => {
                window_menu(hwnd, screen_point(lparam));
                return Some(0);
            }
            _ => {}
        }
        button.map(|_| 0)
    }
}

/// # Safety
///
/// Only for `SetWindowSubclass`, with a pointer from `Rc::<State>::into_raw` as `data`.
unsafe extern "system" fn procedure(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    data: usize,
) -> LRESULT {
    let data = data as *const State;
    // SAFETY: the window holds a count while the subclass is installed. This call takes one more,
    // because the program may drop the frame while it handles the message.
    let state = unsafe {
        Rc::increment_strong_count(data);
        Rc::from_raw(data)
    };
    // SAFETY: passes on the message that this procedure was called with.
    let next = || unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
    match msg {
        WM_NCCALCSIZE if has_frame(hwnd) && !is_minimized(hwnd) => {
            let rect = lparam as *mut RECT;
            // SAFETY: `lparam` points to a RECT, or to NCCALCSIZE_PARAMS that begin with one.
            let window = unsafe { *rect };
            let result = next();
            // SAFETY: as above. Windows has written the client area into it.
            state.give_caption_to_client(hwnd, window, unsafe { &mut *rect });
            result
        }
        WM_NCHITTEST => state.hit_test(hwnd, screen_point(lparam)) as LRESULT,
        WM_NCMOUSEMOVE | WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK | WM_NCLBUTTONUP
        | WM_NCRBUTTONDOWN | WM_NCRBUTTONUP => {
            state.mouse(hwnd, msg, wparam, lparam).unwrap_or_else(next)
        }
        WM_NCMOUSELEAVE | WM_MOUSEMOVE | WM_MOUSELEAVE => {
            state.set_hover(hwnd, None);
            let result = next();
            match msg {
                WM_MOUSEMOVE => state.pointer.set(None),
                _ => state.pointer_left(hwnd, msg == WM_NCMOUSELEAVE),
            }
            result
        }
        WM_ERASEBKGND if canvas::erase(hwnd, wparam as HDC) => 1,
        WM_WINDOWPOSCHANGING => {
            // SAFETY: `lparam` points to the WINDOWPOS that the receiver may change.
            let position = unsafe { &mut *(lparam as *mut WINDOWPOS) };
            if counts_caption(position.flags, state.scaling.get()) {
                position.cy -= hidden_height(hwnd, is_maximized(hwnd));
            }
            next()
        }
        WM_GETMINMAXINFO => {
            let result = next();
            // SAFETY: `lparam` points to the MINMAXINFO that winit has just filled in.
            let info = unsafe { &mut *(lparam as *mut MINMAXINFO) };
            info.ptMinTrackSize.y -= hidden_height(hwnd, false);
            result
        }
        WM_DPICHANGED => {
            state.scaling.set(true);
            let result = next();
            state.scaling.set(false);
            result
        }
        WM_SETTINGCHANGE | WM_DISPLAYCHANGE => {
            state.taskbar.set(None);
            next()
        }
        WM_DEVICECHANGE
            if matches!(wparam as u32, DBT_DEVICEARRIVAL | DBT_DEVICEREMOVECOMPLETE) =>
        {
            (state.sink)(PlatformEvent::DrivesChanged);
            next()
        }
        WM_NCDESTROY => {
            state.detach(hwnd);
            next()
        }
        _ if msg == taskbar::answer() => {
            state.taskbar_answered(hwnd, Edges(wparam), lparam);
            0
        }
        _ => next(),
    }
}

/// Asks for `WM_NCMOUSELEAVE`.
fn track_leave(hwnd: HWND) {
    let mut track = TRACKMOUSEEVENT {
        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: TME_LEAVE | TME_NONCLIENT,
        hwndTrack: hwnd,
        dwHoverTime: 0,
    };
    // SAFETY: `track` has its size set and outlives the call.
    unsafe { TrackMouseEvent(&mut track) };
}

/// Whether a new size comes from winit, which has added a caption to the inner size.
///
/// winit resizes with one call for a wanted inner size and one after a change of the scale. Both
/// leave their own mix of flags, and nothing else tells them from a resize by the user.
fn counts_caption(flags: u32, scaling: bool) -> bool {
    const KIND: u32 = SWP_NOSIZE
        | SWP_NOMOVE
        | SWP_NOZORDER
        | SWP_NOACTIVATE
        | SWP_NOREPOSITION
        | SWP_FRAMECHANGED;
    const SCALED: u32 = SWP_NOZORDER | SWP_NOACTIVATE;
    const WANTED: u32 = SCALED | SWP_NOMOVE | SWP_NOREPOSITION;
    match flags & KIND {
        WANTED => true,
        SCALED => scaling,
        _ => false,
    }
}

/// Takes the caption off a window that has just been created, and keeps its inner size, which the
/// first picture is already being decoded for.
fn drop_caption(hwnd: HWND) {
    let mut rect = RECT::default();
    // SAFETY: `rect` outlives the call.
    let known = unsafe { GetWindowRect(hwnd, &mut rect) } != 0;
    let keeps_size = known && !is_maximized(hwnd) && !is_minimized(hwnd);
    let height = rect.bottom - rect.top - hidden_height(hwnd, false);
    update_frame(hwnd, keeps_size.then_some([rect.right - rect.left, height]));
}

/// Makes Windows ask for the client area again, with a new outer size if there is one.
fn update_frame(hwnd: HWND, size: Option<[i32; 2]>) {
    let flags = SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE;
    let flags = flags | if size.is_none() { SWP_NOSIZE } else { 0 };
    let [width, height] = size.unwrap_or_default();
    // SAFETY: plain numbers, on the thread of the window.
    unsafe { SetWindowPos(hwnd, null_mut(), 0, 0, width, height, flags) };
}

/// By how much the frame that Windows computes for the styles is higher than the real one.
fn hidden_height(hwnd: HWND, maximized: bool) -> i32 {
    if !has_frame(hwnd) {
        return 0;
    }
    let dpi = dpi(hwnd);
    let mut rect = RECT::default();
    // SAFETY: `rect` outlives the call, the rest are numbers.
    unsafe {
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        let extended = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        AdjustWindowRectExForDpi(&mut rect, style, 0, extended, dpi);
    }
    -rect.top - if maximized { border(dpi) } else { 0 }
}

/// Width of the border that Windows keeps around a window that can be resized.
fn border(dpi: u32) -> i32 {
    // SAFETY: queries that take numbers.
    unsafe {
        GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi)
    }
}

fn dpi(hwnd: HWND) -> u32 {
    // SAFETY: a query. It gives 0 for a dead window.
    unsafe { GetDpiForWindow(hwnd) }.max(1)
}

/// winit takes the border away in full screen.
fn has_frame(hwnd: HWND) -> bool {
    // SAFETY: a query. It gives 0 for a dead window.
    unsafe { GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_THICKFRAME != 0 }
}

fn is_maximized(hwnd: HWND) -> bool {
    // SAFETY: a query. It gives 0 for a dead window.
    unsafe { IsZoomed(hwnd) != 0 }
}

fn is_minimized(hwnd: HWND) -> bool {
    // SAFETY: a query. It gives 0 for a dead window.
    unsafe { IsIconic(hwnd) != 0 }
}

/// The two signed halves of `lparam`. They are negative on a monitor left of the first one.
fn screen_point(lparam: LPARAM) -> POINT {
    POINT {
        x: i32::from(lparam as i16),
        y: i32::from((lparam >> 16) as i16),
    }
}

/// The window menu at the pointer. `DefWindowProcW` opens it for Alt+Space only, once the caption
/// belongs to the client area. The menu runs its own message loop, as it does for Alt+Space.
fn window_menu(hwnd: HWND, at: POINT) {
    let maximized = is_maximized(hwnd);
    let entries = [
        (SC_RESTORE, maximized),
        (SC_MOVE, !maximized),
        (SC_SIZE, !maximized),
        (SC_MINIMIZE, true),
        (SC_MAXIMIZE, !maximized),
        (SC_CLOSE, true),
    ];
    // SAFETY: the menu belongs to the window and stays alive with it. The rest are numbers.
    unsafe {
        let menu = GetSystemMenu(hwnd, 0);
        if menu.is_null() {
            return;
        }
        for (entry, enabled) in entries {
            let state = if enabled { MF_ENABLED } else { MF_GRAYED };
            EnableMenuItem(menu, entry, MF_BYCOMMAND | state);
        }
        SetMenuDefaultItem(menu, SC_CLOSE, 0);
        // Otherwise a click elsewhere does not close the menu.
        SetForegroundWindow(hwnd);
        let flags = TPM_RETURNCMD | TPM_RIGHTBUTTON;
        let chosen = TrackPopupMenu(menu, flags, at.x, at.y, 0, hwnd, std::ptr::null());
        if chosen > 0 {
            PostMessageW(hwnd, WM_SYSCOMMAND, chosen as usize, 0);
        }
    }
}
