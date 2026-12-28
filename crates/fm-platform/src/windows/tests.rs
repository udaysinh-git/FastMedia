use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    ClientToScreen, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC,
    GetPixel, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow, ReleaseDC, SelectObject,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, HTBORDER, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCAPTION, HTCLIENT, HTCLOSE,
    HTLEFT, HTMAXBUTTON, HTMINBUTTON, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT, SendMessageW,
    WM_DPICHANGED, WM_ERASEBKGND, WM_NCHITTEST, WM_NCLBUTTONDBLCLK, WM_NCLBUTTONDOWN,
    WM_NCLBUTTONUP, WM_NCMOUSEMOVE,
};
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::platform::pump_events::EventLoopExtPumpEvents;
use winit::platform::windows::EventLoopBuilderExtWindows;
use winit::window::{Fullscreen, Window, WindowId};

use super::hit::{Client, Shape};
use super::taskbar::{Edges, monitor_info};
use crate::{EventSink, PlatformEvent, StripButton, StripLayout, StripRect};

fn rect(x: f32, y: f32, width: f32, height: f32) -> StripRect {
    StripRect {
        x,
        y,
        width,
        height,
    }
}

fn strip(width: f32, scale: f32) -> StripLayout {
    let button = |from_right: f32| {
        let width_of_one = 46.0 * scale;
        rect(
            width - from_right * width_of_one,
            0.0,
            width_of_one,
            40.0 * scale,
        )
    };
    StripLayout {
        height: 40.0 * scale,
        buttons: vec![
            (StripButton::Minimize, button(3.0)),
            (StripButton::Maximize, button(2.0)),
            (StripButton::Close, button(1.0)),
        ],
        interactive: vec![rect(10.0 * scale, 0.0, 60.0 * scale, 40.0 * scale)],
    }
}

fn client(scale: f32, shape: Shape) -> Client {
    Client {
        width: (400.0 * scale) as i32,
        height: (300.0 * scale) as i32,
        scale,
        shape,
    }
}

#[test]
fn every_zone_has_its_answer() {
    for scale in [1.0, 1.5, 2.0] {
        let strip = strip(400.0 * scale, scale);
        let zone = |shape, x: f32, y: f32| {
            client(scale, shape).zone((x * scale) as i32, (y * scale) as i32, &strip)
        };
        let normal = |x, y| zone(Shape::Normal, x, y);
        assert_eq!(normal(150.0, 20.0), HTCAPTION);
        assert_eq!(normal(150.0, 6.0), HTCAPTION);
        assert_eq!(normal(150.0, 39.0), HTCAPTION);
        assert_eq!(normal(150.0, 40.0), HTCLIENT);
        assert_eq!(normal(30.0, 20.0), HTCLIENT);
        assert_eq!(normal(270.0, 20.0), HTMINBUTTON);
        assert_eq!(normal(320.0, 20.0), HTMAXBUTTON);
        assert_eq!(normal(399.0, 20.0), HTCLOSE);
        assert_eq!(normal(150.0, 5.0), HTTOP);
        assert_eq!(normal(320.0, 0.0), HTTOP);
        assert_eq!(normal(150.0, -3.0), HTTOP);
        assert_eq!(normal(150.0, 302.0), HTBOTTOM);
        assert_eq!(normal(-3.0, 150.0), HTLEFT);
        assert_eq!(normal(402.0, 150.0), HTRIGHT);
        assert_eq!(normal(-3.0, 10.0), HTTOPLEFT);
        assert_eq!(normal(10.0, 2.0), HTTOPLEFT);
        assert_eq!(normal(402.0, 10.0), HTTOPRIGHT);
        assert_eq!(normal(390.0, 2.0), HTTOPRIGHT);
        assert_eq!(normal(-3.0, 290.0), HTBOTTOMLEFT);
        assert_eq!(normal(10.0, 302.0), HTBOTTOMLEFT);
        assert_eq!(normal(402.0, 290.0), HTBOTTOMRIGHT);
        assert_eq!(normal(390.0, 302.0), HTBOTTOMRIGHT);

        // The upper edge of a monitor belongs to the strip.
        assert_eq!(zone(Shape::Maximized, 150.0, 0.0), HTCAPTION);
        assert_eq!(zone(Shape::Maximized, 399.0, 0.0), HTCLOSE);
        assert_eq!(zone(Shape::Maximized, -3.0, 150.0), HTBORDER);
        assert_eq!(zone(Shape::FullScreen, 150.0, 0.0), HTCLIENT);
        assert_eq!(zone(Shape::FullScreen, 399.0, 0.0), HTCLOSE);
    }
}

#[test]
fn a_strip_without_height_leaves_all_to_the_client() {
    let hidden = StripLayout::default();
    let client = client(1.0, Shape::Normal);
    assert_eq!(client.zone(150, 10, &hidden), HTCLIENT);
    assert_eq!(client.zone(390, 20, &hidden), HTCLIENT);
    assert_eq!(client.zone(150, 2, &hidden), HTTOP);
}

#[test]
fn a_hidden_taskbar_gets_its_edge() {
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: 100,
        bottom: 100,
    };
    Edges(1 << 3).leave_free(&mut rect);
    assert_eq!([rect.left, rect.top], [0, 0]);
    assert_eq!([rect.right, rect.bottom], [100, 98]);
}

#[test]
fn a_hidden_taskbar_is_looked_for_beside_another_bar() {
    let rect = |left, bottom| RECT {
        left,
        top: 0,
        right: 100,
        bottom,
    };
    let monitor = rect(0, 100);
    assert_eq!(Edges::unreserved(&monitor, &rect(0, 100)), Edges(0b1111));
    // A bar docked at the left, and a hidden taskbar at the bottom.
    let free = Edges::unreserved(&monitor, &rect(20, 100));
    assert_eq!(free, Edges(0b1110));
    assert_eq!(Edges(1 << 3).both(free), Edges(1 << 3));
    // The taskbar has come out for good since the question.
    let free = Edges::unreserved(&monitor, &rect(0, 60));
    assert_eq!(Edges(1 << 3).both(free), Edges(0));
}

/// Windows takes the name for the media panel from the shortcut with the same id.
#[test]
fn the_installer_knows_the_id_of_the_program() {
    let script = include_str!("../../../../packaging/windows/fastmedia.iss");
    let id = super::APP_ID.to_string_lossy();
    assert!(script.contains(&format!("AppUserModelID: \"{id}\"")));
}

/// The whole frame on a real window of winit. All messages are sent on the thread of the window,
/// so each call returns with the answer. The event loop has a deadline.
#[test]
fn the_window_behaves_like_a_native_one() {
    const PATIENCE: Duration = Duration::from_secs(30);
    let mut event_loop = EventLoop::builder().with_any_thread(true).build().unwrap();
    let mut app = App { done: false };
    let begun = Instant::now();
    while !app.done && begun.elapsed() < PATIENCE {
        event_loop.pump_app_events(Some(Duration::from_millis(20)), &mut app);
    }
    assert!(app.done, "the event loop has not started");
}

struct App {
    done: bool,
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if !self.done {
            check(event_loop);
            self.done = true;
        }
    }

    fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, _: WindowEvent) {}
}

fn check(event_loop: &ActiveEventLoop) {
    const SIZE: PhysicalSize<u32> = PhysicalSize::new(400, 300);
    const LEAST: PhysicalSize<u32> = PhysicalSize::new(320, 200);
    let attributes = Window::default_attributes()
        .with_inner_size(SIZE)
        .with_min_inner_size(LEAST)
        .with_visible(false);
    let window = event_loop.create_window(attributes).unwrap();
    let before = window.outer_size();
    let events: Arc<Mutex<Vec<PlatformEvent>>> = Arc::default();
    let sink: EventSink = {
        let events = events.clone();
        Arc::new(move |event| events.lock().unwrap().push(event))
    };
    let take = || std::mem::take(&mut *events.lock().unwrap());
    let mut frame = super::attach_frame(&window, &sink).unwrap();
    frame.set_dark(true);
    assert!(frame.draws_buttons());
    let hwnd = hwnd(&window);
    let scale = window.scale_factor() as f32;

    // The caption is gone and the inner size is the one that was asked for.
    assert_eq!(window.inner_size(), SIZE);
    assert_eq!(window.outer_size().width, before.width);
    assert!(window.outer_size().height < before.height);
    assert_eq!(client_origin(hwnd)[1], outer(hwnd).top);

    // The buttons work before the first layout.
    let at = |x: i32, y: i32| send(hwnd, WM_NCHITTEST, 0, x, y);
    let px = |logical: f32| (logical * scale) as i32;
    let width = SIZE.width as i32;
    assert_eq!(at(width - px(20.0), px(10.0)), HTCLOSE);
    assert_eq!(at(width - px(70.0), px(10.0)), HTMAXBUTTON);
    assert_eq!(at(width - px(110.0), px(10.0)), HTMINBUTTON);
    assert_eq!(at(px(30.0), px(31.0)), HTCAPTION);
    assert_eq!(at(px(30.0), px(33.0)), HTCLIENT);

    frame.set_strip(&strip(SIZE.width as f32, scale));
    let zones = |shown: &str| {
        let size = window.inner_size();
        let (width, height) = (size.width as i32, size.height as i32);
        for (x, y, zone) in [
            (px(80.0), px(20.0), HTCAPTION),
            (px(80.0), px(39.0), HTCAPTION),
            (px(30.0), px(20.0), HTCLIENT),
            (width / 2, height / 2, HTCLIENT),
            (width - px(110.0), px(20.0), HTMINBUTTON),
            (width - px(70.0), px(20.0), HTMAXBUTTON),
            (width - px(20.0), px(20.0), HTCLOSE),
            (width / 2, 1, HTTOP),
            (width / 2, height + 2, HTBOTTOM),
            (-2, height / 2, HTLEFT),
            (width + 1, height / 2, HTRIGHT),
            (-2, 1, HTTOPLEFT),
            (width + 1, 1, HTTOPRIGHT),
            (-2, height + 2, HTBOTTOMLEFT),
            (width + 1, height + 2, HTBOTTOMRIGHT),
        ] {
            assert_eq!(at(x, y), zone, "{x}, {y} of {size:?}, {shown}");
        }
    };
    zones("hidden");

    // Hover, a click, and a press that ends on another button.
    let close = [width - px(20.0), px(20.0)];
    let mouse = |msg, zone: u32| send(hwnd, msg, zone as usize, close[0], close[1]);
    let id = window.id();
    mouse(WM_NCMOUSEMOVE, HTCLOSE);
    mouse(WM_NCMOUSEMOVE, HTCLOSE);
    let hover = PlatformEvent::StripHover(id, Some(StripButton::Close));
    assert_eq!(take(), [hover]);
    mouse(WM_NCLBUTTONDOWN, HTCLOSE);
    assert!(take().is_empty());
    mouse(WM_NCLBUTTONUP, HTCLOSE);
    assert_eq!(take(), [PlatformEvent::StripClick(id, StripButton::Close)]);
    mouse(WM_NCLBUTTONDOWN, HTCLOSE);
    mouse(WM_NCMOUSEMOVE, HTMAXBUTTON);
    mouse(WM_NCLBUTTONUP, HTMAXBUTTON);
    let hover = PlatformEvent::StripHover(id, Some(StripButton::Maximize));
    assert_eq!(take(), [hover]);
    mouse(WM_NCMOUSEMOVE, HTCAPTION);
    let there = Some(close.map(|side| side as f32));
    assert_eq!(
        take(),
        [
            PlatformEvent::StripHover(id, None),
            PlatformEvent::StripPointer(id, there),
        ]
    );
    mouse(WM_NCMOUSEMOVE, HTCAPTION);
    assert!(take().is_empty(), "the pointer has not moved");

    // Sizes that the program asks for are inner sizes, down to the smallest.
    let ask = |size: PhysicalSize<u32>| {
        let _ = window.request_inner_size(size);
        window.inner_size()
    };
    assert_eq!(
        ask(PhysicalSize::new(500, 350)),
        PhysicalSize::new(500, 350)
    );
    assert_eq!(ask(LEAST), LEAST);
    assert_eq!(ask(SIZE), SIZE);

    // A colour that is painted while the window is hidden fills it as it appears, and only then.
    crate::paint_canvas(&window, [0xF0, 0x20, 0x10]);
    assert_eq!(erased(hwnd), Some(0x0010_20F0));
    assert_eq!(erased(hwnd), None);

    // A double click on the caption maximises, and the client area fills the work area.
    window.set_visible(true);
    zones("shown");
    mouse(WM_NCLBUTTONDBLCLK, HTCAPTION);
    assert!(window.is_maximized());
    let monitor = monitor(hwnd);
    let work = monitor.rcWork;
    assert_eq!(client_origin(hwnd), [work.left, work.top]);
    let size = window.inner_size();
    assert_eq!(size.width as i32, work.right - work.left);
    // Two pixels stay free for a taskbar that hides itself.
    let free = work.bottom - work.top - size.height as i32;
    assert!(matches!(free, 0 | 2), "{free} pixels are free");
    assert_eq!(at(px(80.0), 0), HTCAPTION);
    mouse(WM_NCLBUTTONDBLCLK, HTCAPTION);
    assert!(!window.is_maximized());
    assert_eq!(window.inner_size(), SIZE);

    // Full screen has no frame and nothing to drag.
    window.set_fullscreen(Some(Fullscreen::Borderless(None)));
    let whole = monitor.rcMonitor;
    assert_eq!(client_origin(hwnd), [whole.left, whole.top]);
    let size = window.inner_size();
    assert_eq!(size.width as i32, whole.right - whole.left);
    assert_eq!(size.height as i32, whole.bottom - whole.top);
    assert_eq!(at(px(80.0), px(20.0)), HTCLIENT);
    window.set_fullscreen(None);
    assert_eq!(window.inner_size(), SIZE);
    zones("after full screen");

    // Another scale keeps the logical size. Windows itself still reports the old one here.
    let dpi = (scale * 96.0 * 1.5) as usize;
    let suggested = outer(hwnd);
    let suggested = (&raw const suggested) as isize;
    // SAFETY: the rectangle outlives the call, and the window belongs to this thread.
    unsafe { SendMessageW(hwnd, WM_DPICHANGED, dpi | (dpi << 16), suggested) };
    assert_eq!(window.inner_size(), PhysicalSize::new(600, 450));

    drop(frame);
    // The caption is back after the next change of the size.
    let _ = window.request_inner_size(PhysicalSize::new(640, 480));
    assert!(client_origin(hwnd)[1] > outer(hwnd).top);
}

fn hwnd(window: &Window) -> HWND {
    match window.window_handle().unwrap().as_raw() {
        RawWindowHandle::Win32(handle) => handle.hwnd.get() as HWND,
        other => panic!("{other:?}"),
    }
}

/// Sends a message with a point in client coordinates, which it carries as screen coordinates.
fn send(hwnd: HWND, msg: u32, wparam: usize, x: i32, y: i32) -> u32 {
    let [left, top] = client_origin(hwnd);
    let (x, y) = ((left + x) as u16, (top + y) as u16);
    let point = ((u32::from(y) << 16) | u32::from(x)) as i32 as isize;
    // SAFETY: the message holds numbers only, and the window belongs to this thread.
    unsafe { SendMessageW(hwnd, msg, wparam, point) as u32 }
}

/// What the window paints on a small picture when Windows asks it to erase its background.
fn erased(hwnd: HWND) -> Option<u32> {
    // SAFETY: everything that is made here is released here, and the window belongs to this thread.
    unsafe {
        let screen = GetDC(std::ptr::null_mut());
        let dc = CreateCompatibleDC(screen);
        let bitmap = CreateCompatibleBitmap(screen, 8, 8);
        let before = SelectObject(dc, bitmap);
        let is_done = SendMessageW(hwnd, WM_ERASEBKGND, dc as usize, 0) != 0;
        let color = GetPixel(dc, 4, 4);
        SelectObject(dc, before);
        DeleteObject(bitmap);
        DeleteDC(dc);
        ReleaseDC(std::ptr::null_mut(), screen);
        is_done.then_some(color)
    }
}

fn client_origin(hwnd: HWND) -> [i32; 2] {
    let mut point = POINT::default();
    // SAFETY: `point` outlives the call.
    assert_ne!(unsafe { ClientToScreen(hwnd, &mut point) }, 0);
    [point.x, point.y]
}

fn outer(hwnd: HWND) -> RECT {
    let mut rect = RECT::default();
    // SAFETY: `rect` outlives the call.
    assert_ne!(unsafe { GetWindowRect(hwnd, &mut rect) }, 0);
    rect
}

fn monitor(hwnd: HWND) -> MONITORINFO {
    // SAFETY: a query about a live window.
    monitor_info(unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) }).unwrap()
}
