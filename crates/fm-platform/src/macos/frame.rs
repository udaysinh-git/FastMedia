//! The traffic lights and the strip around them.

use std::cell::{Cell, OnceCell, RefCell};
use std::ptr::{NonNull, null_mut};

use block2::RcBlock;
use objc2::rc::{Retained, Weak};
use objc2::runtime::{AnyObject, NSObjectProtocol};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
    NSApplication, NSButton, NSEvent, NSEventMask, NSView, NSViewFrameDidChangeNotification,
    NSWindow, NSWindowButton, NSWindowDidExitFullScreenNotification, NSWindowStyleMask,
};
use objc2_foundation::{
    NSArray, NSNotification, NSNotificationCenter, NSObject, NSPoint, NSRect, NSSize,
    NSUserDefaults, ns_string,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;

use crate::{FrameError, StripLayout, StripRect, WindowFrame};

/// Distance of the traffic lights from the left side of the window, and of our own text from them.
/// All sizes here are points.
const INSET: f64 = 12.0;
/// The strip of the viewer in the UI spec, for the time before the first layout.
const STRIP_HEIGHT: f64 = 32.0;
/// The system resizes the window here, also at the upper edge of the strip.
const BORDER: f64 = 4.0;

pub struct Frame {
    lights: Retained<Lights>,
    monitor: Option<Retained<AnyObject>>,
}

struct State {
    window: Retained<NSWindow>,
    /// Close, minimize and zoom.
    buttons: [Retained<NSButton>; 3],
    /// From one button to the next, as the system places them.
    step: f64,
    strip_height: Cell<f64>,
    interactive: RefCell<Vec<StripRect>>,
    /// Our own changes are reported too.
    placing: Cell<bool>,
    watched: OnceCell<Retained<NSView>>,
}

define_class!(
    // SAFETY: NSObject has no rules for subclasses, and the class has no `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "FastMediaTrafficLights"]
    #[ivars = State]
    struct Lights;

    impl Lights {
        /// The system lays out the title bar again after many changes of the window.
        #[unsafe(method(moved:))]
        fn moved(&self, _: &NSNotification) {
            self.place();
        }
    }

    // SAFETY: the protocol has no further rules.
    unsafe impl NSObjectProtocol for Lights {}
);

impl Lights {
    fn new(window: Retained<NSWindow>, mtm: MainThreadMarker) -> Option<Retained<Self>> {
        let button = |kind| window.standardWindowButton(kind);
        let buttons = [
            button(NSWindowButton::CloseButton)?,
            button(NSWindowButton::MiniaturizeButton)?,
            button(NSWindowButton::ZoomButton)?,
        ];
        let state = State {
            step: buttons[1].frame().origin.x - buttons[0].frame().origin.x,
            window,
            buttons,
            strip_height: Cell::new(STRIP_HEIGHT),
            interactive: RefCell::default(),
            placing: Cell::default(),
            watched: OnceCell::new(),
        };
        let this = Self::alloc(mtm).set_ivars(state);
        // SAFETY: `init` of NSObject takes nothing and returns the object.
        Some(unsafe { msg_send![super(this), init] })
    }

    /// The view with the title bar, which clips the buttons.
    fn container(&self) -> Option<Retained<NSView>> {
        // SAFETY: both views belong to the window, which `self` keeps alive.
        unsafe { self.ivars().buttons[0].superview()?.superview() }
    }

    fn watch(&self) {
        let center = NSNotificationCenter::defaultCenter();
        let watch = |name, object: &AnyObject| {
            // SAFETY: the method takes a notification. `Frame` removes the observer before it goes.
            unsafe {
                center.addObserver_selector_name_object(
                    self,
                    sel!(moved:),
                    Some(name),
                    Some(object),
                );
            }
        };
        let state = self.ivars();
        // SAFETY: constants of AppKit.
        let (view_moved, exited) = unsafe {
            (
                NSViewFrameDidChangeNotification,
                NSWindowDidExitFullScreenNotification,
            )
        };
        watch(exited, &state.window);
        for button in &state.buttons {
            button.setPostsFrameChangedNotifications(true);
            watch(view_moved, button);
        }
        if let Some(container) = self.container() {
            container.setPostsFrameChangedNotifications(true);
            watch(view_moved, &container);
            let _ = state.watched.set(container);
        }
    }

    fn is_full_screen(&self) -> bool {
        let mask = self.ivars().window.styleMask();
        mask.contains(NSWindowStyleMask::FullScreen)
    }

    /// Puts the buttons into the middle of the strip.
    fn place(&self) {
        let state = self.ivars();
        // In full screen they belong to the bar that comes down with the menu bar.
        if self.is_full_screen() || state.placing.replace(true) {
            return;
        }
        let height = state.strip_height.get();
        let window = state.window.frame().size.height;
        if let Some(container) = self.container() {
            let mut frame = container.frame();
            if frame.size.height < height {
                frame.origin.y += frame.size.height - height;
                frame.size.height = height;
                container.setFrame(frame);
            }
        }
        for (index, button) in state.buttons.iter().enumerate() {
            let frame = button.frame();
            let wanted = NSRect::new(
                NSPoint::new(
                    INSET + index as f64 * state.step,
                    window - ((height + frame.size.height) / 2.0).round(),
                ),
                frame.size,
            );
            // SAFETY: the view belongs to the window, which `self` keeps alive.
            let Some(bar) = (unsafe { button.superview() }) else {
                continue;
            };
            let wanted = bar.convertRect_fromView(wanted, None).origin;
            if wanted != frame.origin {
                button.setFrameOrigin(wanted);
            }
        }
        state.placing.set(false);
    }

    /// Where the free part of the strip begins.
    fn end(&self) -> f64 {
        let state = self.ivars();
        INSET + 2.0 * state.step + state.buttons[2].frame().size.width + INSET
    }

    /// Carries out a press on the strip. False when it is not for the strip.
    fn press(&self, event: &NSEvent) -> bool {
        let state = self.ivars();
        let window = &state.window;
        if event.windowNumber() != window.windowNumber() || self.is_full_screen() {
            return false;
        }
        let NSSize { width, height } = window.frame().size;
        let at = event.locationInWindow();
        let (x, y) = (at.x, height - at.y);
        if x < self.end() || x >= width - BORDER || y < BORDER || y >= state.strip_height.get() {
            return false;
        }
        let scale = window.backingScaleFactor();
        let (left, top) = ((x * scale) as f32, (y * scale) as f32);
        let inside = |rect: &StripRect| {
            left >= rect.x
                && left < rect.x + rect.width
                && top >= rect.y
                && top < rect.y + rect.height
        };
        if state.interactive.borrow().iter().any(inside) {
            return false;
        }
        if event.clickCount() == 2 {
            double_click(window);
        } else {
            window.performWindowDragWithEvent(event);
        }
        true
    }
}

/// What the user has chosen in the system settings for a double click on a title bar.
fn double_click(window: &NSWindow) {
    let defaults = NSUserDefaults::standardUserDefaults();
    let action = defaults.stringForKey(ns_string!("AppleActionOnDoubleClick"));
    match action.map(|action| action.to_string()).as_deref() {
        Some("None") => {}
        Some("Minimize") => window.performMiniaturize(None),
        _ => window.performZoom(None),
    }
}

impl Frame {
    pub fn attach(window: &Window, mtm: MainThreadMarker) -> Result<Self, FrameError> {
        let window = ns_window(window)?;
        let lights = Lights::new(window, mtm);
        let lights = lights.ok_or_else(|| FrameError("the window has no buttons".into()))?;
        lights.place();
        lights.watch();
        let weak = Weak::from_retained(&lights);
        // The views would get the press too late: the title bar lies over a part of the strip only,
        // and winit does not tell it from the picture.
        let press = RcBlock::new(move |event: NonNull<NSEvent>| {
            // SAFETY: the system passes an event that lives for the call.
            let used = weak
                .load()
                .is_some_and(|it| it.press(unsafe { event.as_ref() }));
            if used { null_mut() } else { event.as_ptr() }
        });
        // SAFETY: the block returns the event that it was called with, or null.
        let monitor = unsafe {
            NSEvent::addLocalMonitorForEventsMatchingMask_handler(
                NSEventMask::LeftMouseDown,
                &press,
            )
        };
        Ok(Self { lights, monitor })
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        if let Some(monitor) = &self.monitor {
            // SAFETY: the value came from adding the monitor.
            unsafe { NSEvent::removeMonitor(monitor) };
        }
        // SAFETY: the observer that was added.
        unsafe { NSNotificationCenter::defaultCenter().removeObserver(&self.lights) };
    }
}

impl WindowFrame for Frame {
    fn set_strip(&mut self, layout: &StripLayout) {
        let state = self.lights.ivars();
        if *state.interactive.borrow() != layout.interactive {
            state.interactive.replace(layout.interactive.clone());
        }
        // The buttons stay where they are when there is no strip.
        if layout.height > 0.0 {
            let height = f64::from(layout.height) / state.window.backingScaleFactor();
            if state.strip_height.replace(height) != height {
                self.lights.place();
            }
        }
    }

    /// Without an appearance of its own the window follows the system, and winit reports changes.
    fn set_dark(&mut self, dark: bool) {
        let window = &self.lights.ivars().window;
        let app = NSApplication::sharedApplication(self.lights.mtm());
        // SAFETY: constants of AppKit.
        let (light_name, dark_name) = unsafe { (NSAppearanceNameAqua, NSAppearanceNameDarkAqua) };
        let names = NSArray::from_slice(&[light_name, dark_name]);
        let system = app.effectiveAppearance();
        let system = system.bestMatchFromAppearancesWithNames(&names);
        let is_dark = system.is_some_and(|name| *name == *dark_name);
        let own = (is_dark != dark).then(|| {
            let name = if dark { dark_name } else { light_name };
            NSAppearance::appearanceNamed(name)
        });
        let own = own.flatten();
        if own.is_some() || window.appearance().is_some() {
            window.setAppearance(own.as_deref());
        }
    }

    fn draws_buttons(&self) -> bool {
        false
    }

    fn insets(&self) -> [f32; 2] {
        if self.lights.is_full_screen() {
            return [0.0; 2];
        }
        let scale = self.lights.ivars().window.backingScaleFactor();
        [(self.lights.end() * scale) as f32, 0.0]
    }
}

fn ns_window(window: &Window) -> Result<Retained<NSWindow>, FrameError> {
    let handle = window.window_handle();
    let handle = handle.map_err(|error| FrameError(error.to_string()))?;
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return Err(FrameError("not an AppKit window".into()));
    };
    // SAFETY: winit's view, alive while `window` is borrowed.
    let view: &NSView = unsafe { handle.ns_view.cast().as_ref() };
    view.window()
        .ok_or_else(|| FrameError("the view has no window".into()))
}
