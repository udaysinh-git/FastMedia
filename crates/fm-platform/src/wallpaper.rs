//! Sets a picture as the wallpaper of one monitor.

use std::io;
use std::path::Path;

use winit::window::Window;

/// How the picture lies on the monitor.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Fit {
    /// Covers the monitor and is cut at two sides.
    #[default]
    Fill,
    /// All of it can be seen.
    Fit,
    /// In its own size.
    Center,
}

/// What was there before, for [`undo`].
#[derive(Debug)]
pub struct Previous(system::Previous);

/// The end of the work, on any thread. `None` when this system does not tell what was there.
pub type Done = Box<dyn FnOnce(io::Result<Option<Previous>>) + Send>;

/// Sets the picture on the monitor that shows `window`. The file has to stay where it is. Call it on
/// the thread of the event loop. What can take a while happens on another one.
///
/// On Linux the desktop decides about the monitor and the fit, and can ask the user.
pub fn set(window: &Window, file: &Path, fit: Fit, done: Done) {
    system::set(window, file.to_owned(), fit, done);
}

/// Puts the wallpaper back. Call it on the thread of the event loop.
pub fn undo(previous: Previous, done: Done) {
    system::undo(previous.0, done);
}

/// Runs `work` on a thread of its own.
#[cfg(not(target_os = "macos"))]
fn aside(work: impl FnOnce() -> io::Result<Option<system::Previous>> + Send + 'static, done: Done) {
    let run = move || done(work().map(|previous| previous.map(Previous)));
    let thread = std::thread::Builder::new().name("wallpaper".into());
    if let Err(error) = thread.spawn(run) {
        tracing::warn!(%error, "cannot set a wallpaper");
    }
}

#[cfg(windows)]
mod system {
    use std::io;
    use std::path::PathBuf;

    use windows::Win32::Foundation::RECT;
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
        CoUninitialize,
    };
    use windows::Win32::UI::Shell::{
        DESKTOP_WALLPAPER_POSITION, DWPOS_CENTER, DWPOS_FILL, DWPOS_FIT, DesktopWallpaper,
        IDesktopWallpaper,
    };
    use windows::core::{HSTRING, PWSTR, Result};
    use winit::window::Window;

    use super::{Done, Fit};

    #[derive(Debug)]
    pub struct Previous {
        monitor: HSTRING,
        /// Empty when there was a colour only.
        file: HSTRING,
        position: DESKTOP_WALLPAPER_POSITION,
    }

    pub fn set(window: &Window, file: PathBuf, fit: Fit, done: Done) {
        let middle = window.current_monitor().map(|monitor| {
            let (at, size) = (monitor.position(), monitor.size());
            [at.x + size.width as i32 / 2, at.y + size.height as i32 / 2]
        });
        let position = match fit {
            Fit::Fill => DWPOS_FILL,
            Fit::Fit => DWPOS_FIT,
            Fit::Center => DWPOS_CENTER,
        };
        let work = move || {
            let desktop = Desktop::open()?;
            let monitor = desktop.monitor(middle)?;
            let previous = Previous {
                // SAFETY: the interface is alive, and the texts are freed once.
                file: unsafe { owned(desktop.with.GetWallpaper(&monitor)?) },
                // SAFETY: the interface is alive.
                position: unsafe { desktop.with.GetPosition()? },
                monitor,
            };
            let file = HSTRING::from(file.as_path());
            desktop.show(&previous.monitor, &file, position)?;
            Ok(Some(previous))
        };
        super::aside(work, done);
    }

    pub fn undo(previous: Previous, done: Done) {
        let work = move || {
            let desktop = Desktop::open()?;
            desktop.show(&previous.monitor, &previous.file, previous.position)?;
            Ok(None)
        };
        super::aside(work, done);
    }

    struct Desktop {
        with: std::mem::ManuallyDrop<IDesktopWallpaper>,
    }

    impl Desktop {
        fn open() -> io::Result<Self> {
            // SAFETY: a new thread, which `drop` leaves as it was.
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
            // SAFETY: COM is ready on this thread.
            match unsafe { CoCreateInstance(&DesktopWallpaper, None, CLSCTX_ALL) } {
                Ok(with) => Ok(Self {
                    with: std::mem::ManuallyDrop::new(with),
                }),
                Err(error) => {
                    // SAFETY: belongs to the call above.
                    unsafe { CoUninitialize() };
                    Err(error.into())
                }
            }
        }

        /// The one at a point, or the first.
        fn monitor(&self, point: Option<[i32; 2]>) -> Result<HSTRING> {
            // SAFETY: the interface is alive, and each text is freed once.
            unsafe {
                let mut first = None;
                for index in 0..self.with.GetMonitorDevicePathCount()? {
                    let monitor = owned(self.with.GetMonitorDevicePathAt(index)?);
                    // Fails for one that is not connected now.
                    let Ok(place) = self.with.GetMonitorRECT(&monitor) else {
                        continue;
                    };
                    if point.is_some_and(|point| is_in(point, &place)) {
                        return Ok(monitor);
                    }
                    first.get_or_insert(monitor);
                }
                Ok(first.unwrap_or_default())
            }
        }

        fn show(
            &self,
            monitor: &HSTRING,
            file: &HSTRING,
            position: DESKTOP_WALLPAPER_POSITION,
        ) -> Result<()> {
            // SAFETY: the interface is alive and the texts outlive the calls.
            unsafe {
                self.with.SetPosition(position)?;
                if file.is_empty() {
                    return self.with.Enable(false);
                }
                self.with.SetWallpaper(monitor, file)
            }
        }
    }

    impl Drop for Desktop {
        fn drop(&mut self) {
            // SAFETY: the interface goes before COM does, and both only once.
            unsafe {
                std::mem::ManuallyDrop::drop(&mut self.with);
                CoUninitialize();
            }
        }
    }

    fn is_in([x, y]: [i32; 2], place: &RECT) -> bool {
        (place.left..place.right).contains(&x) && (place.top..place.bottom).contains(&y)
    }

    /// # Safety
    ///
    /// Only for a text that a COM call has just returned.
    unsafe fn owned(text: PWSTR) -> HSTRING {
        if text.is_null() {
            return HSTRING::new();
        }
        // SAFETY: the text ends with a zero, is copied, and belongs to the caller.
        unsafe {
            let copy = HSTRING::from_wide(text.as_wide());
            CoTaskMemFree(Some(text.as_ptr().cast()));
            copy
        }
    }
}

#[cfg(target_os = "macos")]
mod system {
    use std::io;
    use std::path::PathBuf;

    use objc2::MainThreadMarker;
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2_app_kit::{
        NSImageScaling, NSScreen, NSWorkspace, NSWorkspaceDesktopImageAllowClippingKey,
        NSWorkspaceDesktopImageScalingKey,
    };
    use objc2_foundation::{NSMutableDictionary, NSNumber, NSString, NSURL};
    use winit::platform::macos::MonitorHandleExtMacOS;
    use winit::window::Window;

    use super::{Done, Fit};

    #[derive(Debug)]
    pub struct Previous {
        /// Of the screen, in the numbers of the desktop.
        origin: [f64; 2],
        address: String,
        scaling: usize,
        clips: bool,
    }

    pub fn set(window: &Window, file: PathBuf, fit: Fit, done: Done) {
        let screen = window.current_monitor().and_then(|m| m.ns_screen());
        done(put(screen, &file, fit).map(|previous| Some(super::Previous(previous))));
    }

    fn put(
        screen: Option<*mut std::ffi::c_void>,
        file: &std::path::Path,
        fit: Fit,
    ) -> io::Result<Previous> {
        let mtm = MainThreadMarker::new().ok_or(io::ErrorKind::Unsupported)?;
        // SAFETY: winit has just taken it from the list of the system, which keeps it alive.
        let screen = screen.and_then(|screen| unsafe { Retained::retain(screen.cast()) });
        let screen = screen.or_else(|| NSScreen::mainScreen(mtm));
        let screen: Retained<NSScreen> = screen.ok_or(io::ErrorKind::NotFound)?;
        let (scaling, clips) = match fit {
            Fit::Fill => (NSImageScaling::ScaleProportionallyUpOrDown, true),
            Fit::Fit => (NSImageScaling::ScaleProportionallyUpOrDown, false),
            Fit::Center => (NSImageScaling::ScaleNone, false),
        };
        let desktop = NSWorkspace::sharedWorkspace();
        let address = desktop.desktopImageURLForScreen(&screen);
        let address = address.and_then(|url| url.absoluteString());
        let options = desktop.desktopImageOptionsForScreen(&screen);
        let number = |key: &NSString| {
            let value = options.as_ref()?.objectForKey(key)?;
            value.downcast::<NSNumber>().ok()
        };
        // SAFETY: constants of AppKit.
        let keys = unsafe {
            (
                NSWorkspaceDesktopImageScalingKey,
                NSWorkspaceDesktopImageAllowClippingKey,
            )
        };
        let origin = screen.frame().origin;
        let previous = Previous {
            origin: [origin.x, origin.y],
            address: address.map(|text| text.to_string()).unwrap_or_default(),
            scaling: number(keys.0).map_or(3, |number| number.as_usize()),
            clips: number(keys.1).is_none_or(|number| number.as_bool()),
        };
        let file = NSURL::fileURLWithPath(&NSString::from_str(&file.to_string_lossy()));
        show(&screen, &file, scaling.0 as usize, clips)?;
        Ok(previous)
    }

    pub fn undo(previous: Previous, done: Done) {
        done(put_back(&previous).map(|()| None));
    }

    fn put_back(previous: &Previous) -> io::Result<()> {
        let mtm = MainThreadMarker::new().ok_or(io::ErrorKind::Unsupported)?;
        let screens = NSScreen::screens(mtm);
        let screen = screens.iter().find(|screen| {
            let origin = screen.frame().origin;
            [origin.x, origin.y] == previous.origin
        });
        let screen = screen.or_else(|| NSScreen::mainScreen(mtm));
        let screen = screen.ok_or(io::ErrorKind::NotFound)?;
        let address = NSURL::URLWithString(&NSString::from_str(&previous.address));
        let address = address.ok_or(io::ErrorKind::NotFound)?;
        show(&screen, &address, previous.scaling, previous.clips)
    }

    fn show(screen: &NSScreen, file: &NSURL, scaling: usize, clips: bool) -> io::Result<()> {
        let options = NSMutableDictionary::<NSString, AnyObject>::new();
        // SAFETY: constants of AppKit.
        unsafe {
            let scaling = NSNumber::new_usize(scaling);
            options.insert(NSWorkspaceDesktopImageScalingKey, &*scaling);
            let clips = NSNumber::new_bool(clips);
            options.insert(NSWorkspaceDesktopImageAllowClippingKey, &*clips);
        }
        // SAFETY: the values have the types that their keys ask for.
        let set = unsafe {
            NSWorkspace::sharedWorkspace()
                .setDesktopImageURL_forScreen_options_error(file, screen, &options)
        };
        set.map_err(|error| io::Error::other(error.localizedDescription().to_string()))
    }
}

/// The portal of the desktop takes the file and does the rest.
#[cfg(target_os = "linux")]
mod system {
    use std::collections::HashMap;
    use std::fs::File;
    use std::io;
    use std::path::PathBuf;
    use std::time::Duration;

    use winit::window::Window;
    use zbus::{Fd, Variant, connection};

    use super::{Done, Fit};

    #[derive(Debug)]
    pub enum Previous {}

    pub fn set(_: &Window, file: PathBuf, _: Fit, done: Done) {
        let work = move || {
            let file = File::open(file)?;
            zbus::block_on(ask(&file)).map_err(io::Error::other)?;
            Ok(None)
        };
        super::aside(work, done);
    }

    pub fn undo(previous: Previous, _: Done) {
        match previous {}
    }

    async fn ask(file: &File) -> zbus::Result<()> {
        let session = connection::Builder::session().method_timeout(Duration::from_secs(30));
        let options = HashMap::from([
            ("show-preview", Variant::from(false)),
            ("set-on", Variant::from("background")),
        ]);
        let portal = "org.freedesktop.portal.Desktop";
        session
            .build()
            .await?
            .call_method(
                Some(portal),
                "/org/freedesktop/portal/desktop",
                Some("org.freedesktop.portal.Wallpaper"),
                "SetWallpaperFile",
                &("", Fd::from(file), options),
            )
            .await?;
        Ok(())
    }
}
