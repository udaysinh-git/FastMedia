/// The name of a system library that the window needs and that cannot be loaded.
///
/// winit loads it on X11 without a way to handle its absence: it panics.
#[cfg(target_os = "linux")]
pub fn missing_library() -> Option<&'static str> {
    const XKB_X11: &str = "libxkbcommon-x11.so.0";
    let set = |name| std::env::var_os(name).is_some_and(|value| !value.is_empty());
    if set("WAYLAND_DISPLAY") || set("WAYLAND_SOCKET") || !set("DISPLAY") {
        return None;
    }
    // SAFETY: the library has no initialisers with preconditions, and nothing of it is used here.
    let found = unsafe { libloading::Library::new(XKB_X11) };
    found.is_err().then_some(XKB_X11)
}

#[cfg(not(target_os = "linux"))]
pub fn missing_library() -> Option<&'static str> {
    None
}

/// The names of the libraries in this process, in the order in which they came.
#[cfg(windows)]
pub fn loaded_libraries() -> Vec<String> {
    use windows_sys::Win32::System::ProcessStatus::{K32EnumProcessModules, K32GetModuleBaseNameW};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut modules = [std::ptr::null_mut(); 512];
    let mut bytes = 0;
    // SAFETY: the pseudo handle is always valid, and the size is that of the array.
    let listed = unsafe {
        let size = size_of_val(&modules) as u32;
        K32EnumProcessModules(GetCurrentProcess(), modules.as_mut_ptr(), size, &mut bytes)
    };
    let count = if listed == 0 { 0 } else { bytes as usize };
    let modules = modules.iter().take(count / size_of::<usize>());
    modules
        .map(|module| {
            let mut name = [0; 260];
            // SAFETY: a library that is gone makes the call fail, and the length is that of the array.
            let length = unsafe {
                let size = name.len() as u32;
                K32GetModuleBaseNameW(GetCurrentProcess(), *module, name.as_mut_ptr(), size)
            };
            String::from_utf16_lossy(&name[..length as usize])
        })
        .collect()
}

/// Only needed where the start waits for many of them.
#[cfg(not(windows))]
pub fn loaded_libraries() -> Vec<String> {
    Vec::new()
}

/// Calls `found` with the name of each library that this process loads from now on, on the thread
/// that loads it. `found` must not load a library or wait for another thread. For measurements.
#[cfg(windows)]
pub fn watch_libraries(found: fn(&str)) {
    use std::ffi::c_void;
    use windows_sys::Win32::Foundation::UNICODE_STRING;

    /// `LDR_DLL_NOTIFICATION_DATA`, up to the field that counts here.
    #[repr(C)]
    struct About {
        flags: u32,
        full_name: *const UNICODE_STRING,
        name: *const UNICODE_STRING,
    }
    type Told = unsafe extern "system" fn(u32, *const About, *mut c_void);
    #[link(name = "ntdll", kind = "raw-dylib")]
    unsafe extern "system" {
        fn LdrRegisterDllNotification(
            flags: u32,
            told: Told,
            context: *mut c_void,
            cookie: *mut *mut c_void,
        ) -> i32;
    }
    const LOADED: u32 = 1;

    unsafe extern "system" fn told(reason: u32, about: *const About, found: *mut c_void) {
        if reason != LOADED {
            return;
        }
        // SAFETY: Windows passes a valid name for the call, and the context is the function that
        // was registered with it.
        let (found, name) = unsafe {
            let name = &*(*about).name;
            let name = std::slice::from_raw_parts(name.Buffer, usize::from(name.Length) / 2);
            (std::mem::transmute::<*mut c_void, fn(&str)>(found), name)
        };
        found(&String::from_utf16_lossy(name));
    }

    let mut cookie = std::ptr::null_mut();
    // SAFETY: the function lives as long as the process, and nobody takes the call back.
    let status = unsafe { LdrRegisterDllNotification(0, told, found as *mut c_void, &mut cookie) };
    if status != 0 {
        tracing::debug!(status, "Windows does not tell about libraries");
    }
}

/// Only needed where the start waits for many of them.
#[cfg(not(windows))]
pub fn watch_libraries(_: fn(&str)) {}
