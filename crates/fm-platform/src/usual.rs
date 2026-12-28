//! What the user has chosen for all programs. Cheap enough to ask each time.

/// Whether the system asks programs not to move things. On macOS it is always no.
#[cfg(windows)]
pub fn reduces_motion() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW,
    };
    let mut animates = 1_i32;
    // SAFETY: this query writes one BOOL.
    let known = unsafe {
        SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut animates).cast(), 0)
    };
    known != 0 && animates == 0
}

/// Whether the system asks programs not to move things. On macOS it is always no.
#[cfg(not(windows))]
pub fn reduces_motion() -> bool {
    #[cfg(target_os = "linux")]
    return desktop::reduces_motion();
    #[cfg(not(target_os = "linux"))]
    false
}

/// Whether the contrast theme of Windows is on.
#[cfg(windows)]
pub fn high_contrast() -> bool {
    use windows_sys::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
    use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETHIGHCONTRAST, SystemParametersInfoW};
    let mut contrast = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    // SAFETY: the structure is writable and says its own size.
    let known = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            contrast.cbSize,
            (&raw mut contrast).cast(),
            0,
        )
    };
    known != 0 && contrast.dwFlags & HCF_HIGHCONTRASTON != 0
}

/// Whether the user wants more contrast. On macOS it is always no.
#[cfg(not(windows))]
pub fn high_contrast() -> bool {
    #[cfg(target_os = "linux")]
    return desktop::high_contrast();
    #[cfg(not(target_os = "linux"))]
    false
}

/// The portal of a Linux desktop can take a while to answer, so a thread asks it. The first call
/// waits for a moment. After that the last answer counts.
#[cfg(target_os = "linux")]
mod desktop {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Mutex, PoisonError};
    use std::time::{Duration, Instant};

    static MOTION: AtomicBool = AtomicBool::new(false);
    static CONTRAST: AtomicBool = AtomicBool::new(false);
    static ASKED: Mutex<Option<Instant>> = Mutex::new(None);

    /// A desktop that runs answers within a few.
    const FIRST: Duration = Duration::from_millis(30);
    /// Between two questions.
    const PAUSE: Duration = Duration::from_secs(3);

    pub fn reduces_motion() -> bool {
        ask();
        MOTION.load(Ordering::Relaxed)
    }

    pub fn high_contrast() -> bool {
        ask();
        CONTRAST.load(Ordering::Relaxed)
    }

    fn ask() {
        let mut asked = ASKED.lock().unwrap_or_else(PoisonError::into_inner);
        if asked.is_some_and(|asked| asked.elapsed() < PAUSE) {
            return;
        }
        let is_first = asked.replace(Instant::now()).is_none();
        drop(asked);
        let (done, answer) = std::sync::mpsc::channel();
        let thread = std::thread::Builder::new().name("preferences".into());
        let started = thread.spawn(move || {
            for (key, flag) in [("reduced-motion", &MOTION), ("contrast", &CONTRAST)] {
                // 1 stands for less motion and for more contrast. Older desktops know no answer.
                let is_on = crate::open_with::appearance(key).is_ok_and(|value| value == 1);
                flag.store(is_on, Ordering::Relaxed);
            }
            let _ = done.send(());
        });
        match started {
            Ok(_) if is_first => {
                let _ = answer.recv_timeout(FIRST);
            }
            Ok(_) => {}
            Err(error) => tracing::warn!(%error, "cannot ask the desktop for its preferences"),
        }
    }
}

/// The longest time between the two clicks of a double click, where the system has one.
#[cfg(windows)]
pub fn double_click_time() -> Option<std::time::Duration> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
    // SAFETY: a query without arguments.
    let time = unsafe { GetDoubleClickTime() };
    Some(std::time::Duration::from_millis(time.into()))
}

/// The longest time between the two clicks of a double click, where the system has one.
#[cfg(not(windows))]
pub fn double_click_time() -> Option<std::time::Duration> {
    None
}
